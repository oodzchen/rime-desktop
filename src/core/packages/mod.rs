pub mod catalog;
pub mod fetcher;
pub mod local_import;
pub mod manifest;
pub mod parser;
pub mod plum2;
pub mod registry;
pub mod transaction;

use crate::core::config::load_effective_config;
use crate::core::packages::catalog::{
    InspectParamOption, InspectSubRecipe, PlumCatalog, is_provides_satisfied,
};
use crate::core::packages::fetcher::{
    ArchiveFetcher, CancelToken, PackageError, ProgressPhase, ProgressUpdate,
};
use crate::core::packages::local_import::{
    LocalImportRequest, display_name_for_local_path, package_id_for_local_path,
    scan_local_plain_rime_files, validate_local_import_source,
};
use crate::core::packages::manifest::{load_manifest, normalize_rel_path};
use crate::core::packages::parser::{
    PatchFileSpec, fallback_scan_rime_files, find_recipe_file, parse_recipe_yaml,
    resolve_install_files,
};
use crate::core::packages::plum2::{
    CatalogRecipeDef, DependencySpec, RecipeStep, RecipeTomlDoc, expand_plum2_template,
    is_dev_aggregator_recipe, parse_recipe_toml, resolve_params, resolve_plum2_install_files,
    step_patch_to_spec,
};
use crate::core::packages::registry::{
    CatalogEntry, PackageSource, builtin_catalog, is_installed_in_dirs, parse_custom_spec,
    source_from_spec,
};
use crate::core::packages::transaction::{
    InstallOptions, InstallOutcome, PackageMeta, UninstallOutcome,
    execute_install_transaction_with_options, execute_uninstall_transaction,
};
use crate::core::patch::{
    RecipePatchOp, save_previously_selected_schema, save_sanitized_schema_list,
};
use crate::core::schema::{is_auxiliary_schema, scan_schemas, schema_file_exists};
use crate::core::types::NetworkSettings;
use crate::core::yaml_io::{cache_root_dir, sanitize_id_for_dir};
use serde_yaml_ng::{Mapping, Value as YamlValue};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Clone)]
pub struct RecipeInspection {
    pub raw_spec: String,
    pub repo_label: String,
    pub resolved_branch: Option<String>,
    pub summary: String,
    pub needs_user_selection: bool,
    pub sub_recipes: Vec<InspectSubRecipe>,
    pub selected_recipe_index: usize,
    pub direct_entry: Option<CatalogEntry>,
    pub is_catalog_meta: bool,
    pub catalog_recipe_id: Option<String>,
    pub catalog_override_id: Option<String>,
    pub catalog_override_name: Option<String>,
}

struct StagingGuard {
    dir: PathBuf,
}

impl StagingGuard {
    fn new(dir: PathBuf) -> Result<Self, String> {
        if dir.exists() {
            let _ = fs::remove_dir_all(&dir);
        }
        fs::create_dir_all(&dir)
            .map_err(|e| format!("创建临时工作目录 {} 失败：{e}", dir.display()))?;
        Ok(Self { dir })
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn sanitize_pkg_dir_name(id: &str) -> String {
    sanitize_id_for_dir(id)
}

#[derive(Default)]
struct InstallPlan {
    files: BTreeMap<String, PathBuf>,
    primary_rel_paths: HashSet<String>,
    patches: Vec<PatchFileSpec>,
    explicit_default_patch: bool,
    select_schema: Option<String>,
    primary_version: Option<String>,
}

struct FinalizedPlan {
    staging_files: Vec<(PathBuf, String)>,
    primary_paths: Vec<String>,
    patch_specs: Vec<PatchFileSpec>,
    explicit_default_patch: bool,
    select_schema: Option<String>,
    primary_version: Option<String>,
}

impl InstallPlan {
    fn insert_files(&mut self, pairs: Vec<(PathBuf, String)>, is_primary: bool) {
        for (src, rel) in pairs {
            if is_primary {
                self.primary_rel_paths.insert(rel.clone());
            }
            self.files.insert(rel, src);
        }
    }

    fn push_patch(&mut self, spec: PatchFileSpec) {
        if spec.target_file == "default.custom.yaml" {
            self.explicit_default_patch = true;
        }
        self.patches.push(spec);
    }

    fn into_finalized(self) -> FinalizedPlan {
        FinalizedPlan {
            staging_files: self
                .files
                .into_iter()
                .map(|(rel, src)| (src, rel))
                .collect(),
            primary_paths: self.primary_rel_paths.into_iter().collect(),
            patch_specs: self.patches,
            explicit_default_patch: self.explicit_default_patch,
            select_schema: self.select_schema,
            primary_version: self.primary_version,
        }
    }
}

struct InstallSession<'a> {
    fetcher: &'a ArchiveFetcher,
    user_dir: &'a Path,
    shared_dirs: &'a [PathBuf],
    api_base: &'a str,
    web_base: &'a str,
    raw_base: &'a str,
    staging_root: &'a Path,
    cancel: &'a CancelToken,
    on_progress: &'a mut dyn FnMut(ProgressUpdate),
    root_repo: Option<String>,
    repo_cache: HashMap<(String, String), (PathBuf, String)>,
    repo_counter: usize,
    in_progress_nodes: HashSet<String>,
    completed_nodes: HashSet<String>,
    plan: InstallPlan,
}

impl<'a> InstallSession<'a> {
    fn check_cancel(&self) -> Result<(), PackageError> {
        if self.cancel.is_cancelled() {
            Err(PackageError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn ensure_repo_extracted(
        &mut self,
        repo: &str,
        branch: Option<&str>,
    ) -> Result<(PathBuf, String, String), PackageError> {
        self.check_cancel()?;

        let resolved_ref = if let Some(b) = branch {
            b.to_string()
        } else {
            self.fetcher
                .fetch_default_branch(self.api_base, repo)
                .unwrap_or_else(|| "main".to_string())
        };

        let cache_key = (repo.to_string(), resolved_ref.clone());
        if let Some((dir, version)) = self.repo_cache.get(&cache_key) {
            return Ok((dir.clone(), version.clone(), resolved_ref));
        }

        (self.on_progress)(ProgressUpdate {
            phase: ProgressPhase::Resolving,
            message: format!("正在获取 {repo}@{resolved_ref} 版本信息..."),
            downloaded_bytes: 0,
            total_bytes: None,
        });

        let source = PackageSource::GitHubRecipe {
            repo: repo.to_string(),
            branch: Some(resolved_ref.clone()),
            recipe_path: None,
            args: Vec::new(),
        };
        let remote = self
            .fetcher
            .resolve_remote_info_with_bases(&source, self.api_base, self.web_base)
            .map_err(PackageError::Message)?;

        self.check_cancel()?;

        let idx = self.repo_counter;
        self.repo_counter += 1;
        let repo_dir_base = self.staging_root.join(format!("repo-{idx}"));
        let archive_path = repo_dir_base.join("archive.zip");
        let extracted_dir = repo_dir_base.join("src");
        fs::create_dir_all(&repo_dir_base)
            .map_err(|e| PackageError::Message(format!("创建临时目录失败：{e}")))?;

        let on_prog = &mut *self.on_progress;
        self.fetcher.download_repo_archive_with_fallback(
            self.web_base,
            repo,
            branch,
            &remote.download_url,
            &archive_path,
            self.cancel,
            &mut |dl, total| {
                on_prog(ProgressUpdate {
                    phase: ProgressPhase::Downloading,
                    message: format!("正在下载 {repo}@{resolved_ref}..."),
                    downloaded_bytes: dl,
                    total_bytes: total,
                });
            },
        )?;

        (self.on_progress)(ProgressUpdate {
            phase: ProgressPhase::Extracting,
            message: format!("正在解压 {repo}@{resolved_ref}..."),
            downloaded_bytes: 0,
            total_bytes: None,
        });

        let on_prog = &mut *self.on_progress;
        ArchiveFetcher::extract_zip_to_staging(
            &archive_path,
            &extracted_dir,
            true,
            self.cancel,
            &mut |done, total| {
                on_prog(ProgressUpdate {
                    phase: ProgressPhase::Extracting,
                    message: format!("正在解压 {repo} ({done}/{total})..."),
                    downloaded_bytes: done as u64,
                    total_bytes: Some(total as u64),
                });
            },
        )?;
        let _ = fs::remove_file(&archive_path);

        self.repo_cache
            .insert(cache_key, (extracted_dir.clone(), remote.version.clone()));
        Ok((extracted_dir, remote.version, resolved_ref))
    }

    fn resolve_remote_recipe(
        &mut self,
        repo: &str,
        branch: Option<&str>,
        sub_recipe: Option<&str>,
        user_args: &[(String, String)],
        lexical_catalog: &PlumCatalog,
        is_primary: bool,
    ) -> Result<(), PackageError> {
        // Fast path: for a remote sub-recipe pointing at a pure meta-recipe in catalog.toml
        // (no source/install and no relative `./` references, e.g. `rimeinn/rime-moran@main:standard`),
        // fetch only catalog.toml instead of downloading the entire source-branch ZIP (~85 MB).
        if let Some(sub) = sub_recipe {
            let resolved_ref = if let Some(b) = branch {
                b.to_string()
            } else {
                self.fetcher
                    .fetch_default_branch(self.api_base, repo)
                    .unwrap_or_else(|| "main".to_string())
            };
            let cache_key = (repo.to_string(), resolved_ref.clone());
            if !self.repo_cache.contains_key(&cache_key) {
                let cat_url = format!("{}/{repo}/{resolved_ref}/catalog.toml", self.raw_base);
                if let Ok(Some(cat_raw)) = self.fetcher.fetch_text_optional(&cat_url)
                    && let Ok(repo_cat) = PlumCatalog::from_toml_str(&cat_raw)
                    && let Some(def) = repo_cat.get(sub).cloned()
                    && is_pure_remote_meta_catalog_def(&def)
                {
                    self.check_cancel()?;
                    let mut sorted_args: Vec<(String, String)> = user_args.to_vec();
                    sorted_args.sort();
                    let node_key = format!(
                        "remote-meta:{repo}@{resolved_ref}:{sub}:{}",
                        sorted_args
                            .iter()
                            .map(|(k, v)| format!("{k}={v}"))
                            .collect::<Vec<_>>()
                            .join(",")
                    );
                    if self.completed_nodes.contains(&node_key) {
                        return Ok(());
                    }
                    if !self.in_progress_nodes.insert(node_key.clone()) {
                        return Err(PackageError::Message(format!("检测到循环依赖：{node_key}")));
                    }

                    if is_primary && self.plan.primary_version.is_none() {
                        let source = PackageSource::GitHubRecipe {
                            repo: repo.to_string(),
                            branch: Some(resolved_ref.clone()),
                            recipe_path: None,
                            args: Vec::new(),
                        };
                        let ver = self
                            .fetcher
                            .resolve_remote_info_with_bases(&source, self.api_base, self.web_base)
                            .map(|info| info.version)
                            .unwrap_or_else(|_| resolved_ref.clone());
                        self.plan.primary_version = Some(ver);
                    }

                    let active_catalog = lexical_catalog.overlay(&repo_cat);
                    let res = self.execute_catalog_def(
                        self.staging_root,
                        self.staging_root,
                        Some(repo),
                        &def,
                        user_args,
                        &active_catalog,
                        is_primary,
                    );
                    self.in_progress_nodes.remove(&node_key);
                    if res.is_ok() {
                        self.completed_nodes.insert(node_key);
                    }
                    return res;
                }
            }
        }

        let (extracted_dir, version, _resolved_ref) = self.ensure_repo_extracted(repo, branch)?;
        if is_primary && self.plan.primary_version.is_none() {
            self.plan.primary_version = Some(version);
        }
        self.resolve_recipe_in_dir(
            &extracted_dir,
            &extracted_dir,
            Some(repo),
            sub_recipe,
            user_args,
            lexical_catalog,
            is_primary,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_recipe_in_dir(
        &mut self,
        repo_root: &Path,
        recipe_dir: &Path,
        repo_id: Option<&str>,
        sub_recipe: Option<&str>,
        user_args: &[(String, String)],
        lexical_catalog: &PlumCatalog,
        is_primary: bool,
    ) -> Result<(), PackageError> {
        self.check_cancel()?;

        let mut sorted_args: Vec<(String, String)> = user_args.to_vec();
        sorted_args.sort();
        let node_key = format!(
            "dir:{}|{}|{}|{}",
            repo_id.unwrap_or("local"),
            recipe_dir.display(),
            sub_recipe.unwrap_or(""),
            sorted_args
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(",")
        );
        if self.completed_nodes.contains(&node_key) {
            return Ok(());
        }
        if !self.in_progress_nodes.insert(node_key.clone()) {
            return Err(PackageError::Message(format!("检测到循环依赖：{node_key}")));
        }

        let res = self.resolve_recipe_in_dir_inner(
            repo_root,
            recipe_dir,
            repo_id,
            sub_recipe,
            user_args,
            lexical_catalog,
            is_primary,
        );

        self.in_progress_nodes.remove(&node_key);
        if res.is_ok() {
            self.completed_nodes.insert(node_key);
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_recipe_in_dir_inner(
        &mut self,
        repo_root: &Path,
        recipe_dir: &Path,
        repo_id: Option<&str>,
        sub_recipe: Option<&str>,
        user_args: &[(String, String)],
        lexical_catalog: &PlumCatalog,
        is_primary: bool,
    ) -> Result<(), PackageError> {
        // Overlay repo-local catalog.toml into lexical scope if present.
        let local_cat_path = repo_root.join("catalog.toml");
        let active_catalog = if local_cat_path.is_file() {
            match PlumCatalog::load_from_file(&local_cat_path) {
                Ok(repo_cat) => lexical_catalog.overlay(&repo_cat),
                Err(_) => lexical_catalog.clone(),
            }
        } else {
            lexical_catalog.clone()
        };

        if let Some(sub) = sub_recipe {
            let clean_sub = normalize_rel_path(sub).map_err(PackageError::Message)?;

            // 1. `<recipe_dir>/<sub>.recipe.toml` or `<recipe_dir>/<sub>/recipe.toml`
            let direct_toml = recipe_dir.join(format!("{clean_sub}.recipe.toml"));
            let exact_toml = recipe_dir.join(&clean_sub);
            let subdir_toml = recipe_dir.join(&clean_sub).join("recipe.toml");
            if direct_toml.is_file() {
                let raw = fs::read_to_string(&direct_toml)
                    .map_err(|e| PackageError::Message(format!("读取子配方失败：{e}")))?;
                let doc = parse_recipe_toml(&raw).map_err(PackageError::Message)?;
                return self.execute_recipe_toml(
                    repo_root,
                    direct_toml.parent().unwrap_or(recipe_dir),
                    repo_id,
                    &doc,
                    user_args,
                    &active_catalog,
                    is_primary,
                    false,
                );
            }
            if exact_toml.is_file() && clean_sub.ends_with(".toml") {
                let raw = fs::read_to_string(&exact_toml)
                    .map_err(|e| PackageError::Message(format!("读取子配方失败：{e}")))?;
                let doc = parse_recipe_toml(&raw).map_err(PackageError::Message)?;
                return self.execute_recipe_toml(
                    repo_root,
                    exact_toml.parent().unwrap_or(recipe_dir),
                    repo_id,
                    &doc,
                    user_args,
                    &active_catalog,
                    is_primary,
                    false,
                );
            }
            if subdir_toml.is_file() {
                let raw = fs::read_to_string(&subdir_toml)
                    .map_err(|e| PackageError::Message(format!("读取子配方失败：{e}")))?;
                let doc = parse_recipe_toml(&raw).map_err(PackageError::Message)?;
                return self.execute_recipe_toml(
                    repo_root,
                    subdir_toml.parent().unwrap_or(recipe_dir),
                    repo_id,
                    &doc,
                    user_args,
                    &active_catalog,
                    is_primary,
                    false,
                );
            }

            // 2. Repo's own catalog.toml entry `[recipes.<sub>]`
            if let Some(cat_def) = active_catalog.get(&clean_sub).cloned()
                && local_cat_path.is_file()
                && PlumCatalog::load_from_file(&local_cat_path)
                    .ok()
                    .is_some_and(|rc| rc.get(&clean_sub).is_some())
            {
                return self.execute_catalog_def(
                    repo_root,
                    recipe_dir,
                    repo_id,
                    &cat_def,
                    user_args,
                    &active_catalog,
                    is_primary,
                );
            }

            // 3. Plum v1 YAML recipe fallback
            if let Some(yaml_file) = find_recipe_file(recipe_dir, Some(&clean_sub)) {
                return self
                    .execute_recipe_yaml_file(recipe_dir, &yaml_file, user_args, is_primary);
            }

            return Err(PackageError::Message(format!(
                "仓库 `{}` 中未找到指定配方 `{sub}`",
                repo_id.unwrap_or("local")
            )));
        }

        // No sub-recipe specified:
        // 1. `<recipe_dir>/recipe.toml`
        let root_toml = recipe_dir.join("recipe.toml");
        if root_toml.is_file() {
            let raw = fs::read_to_string(&root_toml)
                .map_err(|e| PackageError::Message(format!("读取 recipe.toml 失败：{e}")))?;
            let doc = parse_recipe_toml(&raw).map_err(PackageError::Message)?;

            // Redirect dev aggregator repositories (like rimeinn/rime-moran@main) to standard/full if catalog defines them.
            if is_dev_aggregator_recipe(&doc)
                && local_cat_path.is_file()
                && let Ok(repo_cat) = PlumCatalog::load_from_file(&local_cat_path)
                && let Some(target_def) = repo_cat
                    .get("standard")
                    .or_else(|| repo_cat.get("full"))
                    .cloned()
            {
                return self.execute_catalog_def(
                    repo_root,
                    recipe_dir,
                    repo_id,
                    &target_def,
                    user_args,
                    &active_catalog,
                    is_primary,
                );
            }

            return self.execute_recipe_toml(
                repo_root,
                recipe_dir,
                repo_id,
                &doc,
                user_args,
                &active_catalog,
                is_primary,
                true,
            );
        }

        // 2. Plum v1 `recipe.yaml` / `others/recipes/full.recipe.yaml`
        if let Some(yaml_file) = find_recipe_file(recipe_dir, None) {
            return self.execute_recipe_yaml_file(recipe_dir, &yaml_file, user_args, is_primary);
        }

        // 3. `catalog.toml` without `recipe.toml`/`recipe.yaml`: guide user with available recipes.
        if local_cat_path.is_file()
            && let Ok(repo_cat) = PlumCatalog::load_from_file(&local_cat_path)
        {
            let names: Vec<String> = repo_cat
                .selectable_user_recipes()
                .iter()
                .take(8)
                .map(|r| r.id.clone())
                .collect();
            if !names.is_empty() {
                return Err(PackageError::Message(format!(
                    "该仓库包含 catalog.toml 多配方集合，请点击「解析配方」选择子配方（可选：{}）",
                    names.join("、")
                )));
            }
        }

        // 4. Fallback scan for simple schema repos without recipe files.
        let files = fallback_scan_rime_files(recipe_dir).map_err(PackageError::Message)?;
        if files.is_empty() && repo_id.is_some() {
            return Err(PackageError::Message(format!(
                "仓库 `{}` 未包含可识别的配方文件或 Rime 方案文件",
                repo_id.unwrap_or("unknown")
            )));
        }
        self.plan.insert_files(files, is_primary);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_recipe_toml(
        &mut self,
        repo_root: &Path,
        recipe_dir: &Path,
        repo_id: Option<&str>,
        doc: &RecipeTomlDoc,
        user_args: &[(String, String)],
        lexical_catalog: &PlumCatalog,
        is_primary: bool,
        is_root_recipe_toml: bool,
    ) -> Result<(), PackageError> {
        let params = resolve_params(&doc.params, user_args, true).map_err(PackageError::Message)?;
        let active_catalog = self.load_lexical_catalogs(
            repo_root,
            recipe_dir,
            &doc.recipe.catalogs,
            lexical_catalog,
        )?;

        // Resolve dependencies first in declared order.
        for dep in &doc.recipe.dependencies {
            self.resolve_dependency_spec(repo_root, recipe_dir, dep, &params, &active_catalog)?;
        }

        // Resolve files:
        // - If `recipe.source` is specified, follow that source.
        // - Else if `[install]` is specified, apply it against `recipe_dir`.
        // - Else if it's a repo root `recipe.toml`, apply Plum 2.0 default rules.
        if let Some(src_raw) = &doc.recipe.source {
            let expanded_src =
                expand_plum2_template(src_raw, &params).map_err(PackageError::Message)?;
            self.resolve_source_ref(
                repo_root,
                recipe_dir,
                &expanded_src,
                &[],
                &active_catalog,
                is_primary,
            )?;
        } else if doc.install.is_some() || is_root_recipe_toml {
            let files = resolve_plum2_install_files(recipe_dir, doc.install.as_ref())
                .map_err(PackageError::Message)?;
            self.plan.insert_files(files, is_primary);
        }

        // Execute ordered steps.
        let _ = repo_id;
        self.execute_steps(repo_root, recipe_dir, &doc.steps, &params, &active_catalog)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_catalog_def(
        &mut self,
        repo_root: &Path,
        recipe_dir: &Path,
        _parent_repo_id: Option<&str>,
        def: &CatalogRecipeDef,
        user_args: &[(String, String)],
        lexical_catalog: &PlumCatalog,
        is_primary: bool,
    ) -> Result<(), PackageError> {
        let params = resolve_params(&def.params, user_args, true).map_err(PackageError::Message)?;
        let active_catalog =
            self.load_lexical_catalogs(repo_root, recipe_dir, &def.catalogs, lexical_catalog)?;

        for dep in &def.dependencies {
            self.resolve_dependency_spec(repo_root, recipe_dir, dep, &params, &active_catalog)?;
        }

        if let Some(src_raw) = &def.source {
            let expanded_src =
                expand_plum2_template(src_raw, &params).map_err(PackageError::Message)?;
            let src_is_primary = is_primary || self.is_same_as_root_repo(&expanded_src);
            self.resolve_source_ref(
                repo_root,
                recipe_dir,
                &expanded_src,
                &[],
                &active_catalog,
                src_is_primary,
            )?;
        } else if let Some(ref install) = def.install {
            let files = resolve_plum2_install_files(recipe_dir, Some(install))
                .map_err(PackageError::Message)?;
            self.plan.insert_files(files, is_primary);
        }

        self.execute_steps(repo_root, recipe_dir, &def.steps, &params, &active_catalog)?;
        Ok(())
    }

    fn execute_recipe_yaml_file(
        &mut self,
        recipe_dir: &Path,
        recipe_file: &Path,
        user_args: &[(String, String)],
        is_primary: bool,
    ) -> Result<(), PackageError> {
        let raw_recipe = fs::read_to_string(recipe_file)
            .map_err(|e| PackageError::Message(format!("读取配方文件失败：{e}")))?;
        let parsed = parse_recipe_yaml(&raw_recipe, user_args).map_err(PackageError::Message)?;

        for dl_spec in &parsed.download_files {
            let dest = recipe_dir.join(&dl_spec.local_path);
            let on_prog = &mut *self.on_progress;
            self.fetcher.download_file_streaming(
                &dl_spec.url,
                &dest,
                self.cancel,
                &mut |dl, total| {
                    on_prog(ProgressUpdate {
                        phase: ProgressPhase::Downloading,
                        message: format!("正在下载附加资源 {}...", dl_spec.local_path),
                        downloaded_bytes: dl,
                        total_bytes: total,
                    });
                },
            )?;
        }

        let files = if parsed.install_files.is_empty() {
            if parsed.patch_files.is_empty() {
                fallback_scan_rime_files(recipe_dir).map_err(PackageError::Message)?
            } else {
                Vec::new()
            }
        } else {
            resolve_install_files(recipe_dir, &parsed.install_files)
                .map_err(PackageError::Message)?
        };

        self.plan.insert_files(files, is_primary);
        for ps in parsed.patch_files {
            self.plan.push_patch(ps);
        }
        Ok(())
    }

    fn load_lexical_catalogs(
        &mut self,
        repo_root: &Path,
        base_dir: &Path,
        catalog_refs: &[String],
        current: &PlumCatalog,
    ) -> Result<PlumCatalog, PackageError> {
        let mut out = current.clone();
        for cref in catalog_refs {
            let trimmed = cref.trim();
            if trimmed.is_empty() {
                continue;
            }
            if is_relative_path_ref(trimmed) {
                let target = base_dir.join(trimmed);
                let file = if target.is_dir() {
                    target.join("catalog.toml")
                } else {
                    target
                };
                if file.is_file()
                    && let Ok(canon_root) = repo_root.canonicalize()
                    && let Ok(canon_file) = file.canonicalize()
                    && canon_file.starts_with(&canon_root)
                    && let Ok(cat) = PlumCatalog::load_from_file(&canon_file)
                {
                    out = out.overlay(&cat);
                }
            } else if trimmed.contains('/') {
                let (repo_part, file_opt) = match trimmed.split_once(':') {
                    Some((r, f)) => (r.trim(), Some(f.trim())),
                    None => (trimmed, None),
                };
                let (repo_slug, branch) = match repo_part.split_once('@') {
                    Some((r, b)) => (r.trim(), Some(b.trim())),
                    None => (repo_part, None),
                };
                let (extracted, _, _) = self.ensure_repo_extracted(repo_slug, branch)?;
                let cat_path = match file_opt {
                    Some(f) if !f.is_empty() => extracted.join(f),
                    _ => extracted.join("catalog.toml"),
                };
                if cat_path.is_file()
                    && let Ok(cat) = PlumCatalog::load_from_file(&cat_path)
                {
                    out = out.overlay(&cat);
                }
            }
        }
        Ok(out)
    }

    fn execute_steps(
        &mut self,
        repo_root: &Path,
        recipe_dir: &Path,
        steps: &[RecipeStep],
        params: &HashMap<String, String>,
        active_catalog: &PlumCatalog,
    ) -> Result<(), PackageError> {
        for step in steps {
            match step {
                RecipeStep::ShortRecipe(raw_ref) => {
                    let dep = DependencySpec::Short(raw_ref.clone());
                    self.resolve_dependency_spec(
                        repo_root,
                        recipe_dir,
                        &dep,
                        params,
                        active_catalog,
                    )?;
                }
                RecipeStep::CallRecipe {
                    recipe,
                    params: call_params,
                } => {
                    let dep = DependencySpec::Detailed {
                        recipe: recipe.clone(),
                        params: call_params.clone(),
                    };
                    self.resolve_dependency_spec(
                        repo_root,
                        recipe_dir,
                        &dep,
                        params,
                        active_catalog,
                    )?;
                }
                RecipeStep::AddSchemas { add } => {
                    let mut items = Vec::new();
                    for raw_id in add {
                        let id =
                            expand_plum2_template(raw_id, params).map_err(PackageError::Message)?;
                        let mut m = Mapping::new();
                        m.insert(YamlValue::String("schema".into()), YamlValue::String(id));
                        items.push(YamlValue::Mapping(m));
                    }
                    if !items.is_empty() {
                        self.plan.push_patch(PatchFileSpec {
                            target_file: "default.custom.yaml".to_string(),
                            ops: vec![RecipePatchOp::AppendListItems {
                                path: "schema_list/+".to_string(),
                                items,
                            }],
                        });
                    }
                }
                RecipeStep::Patch { patch } => {
                    let expanded = plum2::PatchStepSpec {
                        config: expand_plum2_template(&patch.config, params)
                            .map_err(PackageError::Message)?,
                        key: expand_plum2_template(&patch.key, params)
                            .map_err(PackageError::Message)?,
                        value: expand_plum2_template(&patch.value, params)
                            .map_err(PackageError::Message)?,
                    };
                    let spec = step_patch_to_spec(&expanded).map_err(PackageError::Message)?;
                    self.plan.push_patch(spec);
                }
                RecipeStep::SelectSchema { select } => {
                    let id =
                        expand_plum2_template(select, params).map_err(PackageError::Message)?;
                    if !id.trim().is_empty() {
                        self.plan.select_schema = Some(id.trim().to_string());
                    }
                }
            }
        }
        Ok(())
    }

    fn is_same_as_root_repo(&self, raw_ref: &str) -> bool {
        let Some(root) = &self.root_repo else {
            return false;
        };
        let clean = raw_ref.trim().trim_start_matches(':');
        let head = clean.split(':').next().unwrap_or(clean);
        let repo = head.split('@').next().unwrap_or(head);
        repo == root
    }

    fn resolve_dependency_spec(
        &mut self,
        repo_root: &Path,
        recipe_dir: &Path,
        dep: &DependencySpec,
        params: &HashMap<String, String>,
        active_catalog: &PlumCatalog,
    ) -> Result<(), PackageError> {
        let raw_ref =
            expand_plum2_template(dep.recipe_ref(), params).map_err(PackageError::Message)?;
        let mut call_args = Vec::new();
        if let DependencySpec::Detailed {
            params: dep_params, ..
        } = dep
        {
            for (k, v) in dep_params {
                let ev = expand_plum2_template(v, params).map_err(PackageError::Message)?;
                call_args.push((k.clone(), ev));
            }
        }
        self.resolve_source_ref(
            repo_root,
            recipe_dir,
            &raw_ref,
            &call_args,
            active_catalog,
            false,
        )
    }

    fn resolve_source_ref(
        &mut self,
        repo_root: &Path,
        recipe_dir: &Path,
        raw_ref: &str,
        args: &[(String, String)],
        active_catalog: &PlumCatalog,
        is_primary: bool,
    ) -> Result<(), PackageError> {
        let trimmed = raw_ref.trim();
        if trimmed.is_empty() {
            return Ok(());
        }

        // 1. Relative local path dependency (e.g. `./common`, `../../lib`, `.`)
        if is_relative_path_ref(trimmed) {
            let (rel_path, sub_opt) = match trimmed.split_once(':') {
                Some((p, s)) if !s.trim().is_empty() => (p.trim(), Some(s.trim())),
                _ => (trimmed, None),
            };
            let target = recipe_dir.join(rel_path);
            let canon_root = repo_root
                .canonicalize()
                .map_err(|e| PackageError::Message(format!("无法访问根目录：{e}")))?;
            let canon_target = target.canonicalize().map_err(|e| {
                PackageError::Message(format!("本地依赖路径 `{rel_path}` 不存在：{e}"))
            })?;
            if !canon_target.starts_with(&canon_root) {
                return Err(PackageError::Message(format!(
                    "本地依赖路径 `{rel_path}` 超出仓库边界"
                )));
            }
            if canon_target.is_file() {
                let raw = fs::read_to_string(&canon_target)
                    .map_err(|e| PackageError::Message(format!("读取依赖配方失败：{e}")))?;
                let doc = parse_recipe_toml(&raw).map_err(PackageError::Message)?;
                let root_repo = self.root_repo.clone();
                return self.execute_recipe_toml(
                    repo_root,
                    canon_target.parent().unwrap_or(repo_root),
                    root_repo.as_deref(),
                    &doc,
                    args,
                    active_catalog,
                    true,
                    false,
                );
            }
            let root_repo = self.root_repo.clone();
            return self.resolve_recipe_in_dir(
                repo_root,
                &canon_target,
                root_repo.as_deref(),
                sub_opt,
                args,
                active_catalog,
                true,
            );
        }

        // Split `<head>` and optional `:<sub_recipe>`
        let clean = trimmed.strip_prefix(':').unwrap_or(trimmed);
        let (head, sub_opt) = match clean.split_once(':') {
            Some((h, s)) if !s.trim().is_empty() => (h.trim(), Some(s.trim())),
            _ => (clean, None),
        };

        // 2. Explicit `owner/repo[@branch][:sub]`
        if head.contains('/') {
            let (repo_slug, branch) = match head.split_once('@') {
                Some((r, b)) => (r.trim(), Some(b.trim())),
                None => (head, None),
            };
            let same_root = self.root_repo.as_deref().is_some_and(|r| r == repo_slug);
            return self.resolve_remote_recipe(
                repo_slug,
                branch,
                sub_opt,
                args,
                active_catalog,
                is_primary || same_root,
            );
        }

        // 3. Catalog alias (`prelude`, `octagram-hans`, `moran-hans:standard`, etc.)
        if let Some(def) = active_catalog.get(head).cloned() {
            let is_same_repo_alias = def
                .source
                .as_deref()
                .is_some_and(|s| self.is_same_as_root_repo(s));

            // Skip already satisfied external dependencies to avoid redundant downloads and clobbering user setup.
            if !is_primary
                && !is_same_repo_alias
                && sub_opt.is_none()
                && !def.provides.is_empty()
                && is_provides_satisfied(self.user_dir, self.shared_dirs, &def.provides)
            {
                return Ok(());
            }

            if let Some(sub) = sub_opt
                && let Some(src_str) = &def.source
            {
                let (repo_part, branch) = match src_str.split_once('@') {
                    Some((r, b)) => (r.trim(), Some(b.trim())),
                    None => (src_str.trim(), None),
                };
                if repo_part.contains('/') {
                    return self.resolve_remote_recipe(
                        repo_part,
                        branch,
                        Some(sub),
                        args,
                        active_catalog,
                        is_primary || is_same_repo_alias,
                    );
                }
                let target = recipe_dir.join(repo_part);
                if target.is_dir() {
                    let root_repo = self.root_repo.clone();
                    return self.resolve_recipe_in_dir(
                        repo_root,
                        &target,
                        root_repo.as_deref(),
                        Some(sub),
                        args,
                        active_catalog,
                        is_primary || is_same_repo_alias,
                    );
                }
            }

            let root_repo = self.root_repo.clone();
            return self.execute_catalog_def(
                repo_root,
                recipe_dir,
                root_repo.as_deref(),
                &def,
                args,
                active_catalog,
                is_primary || is_same_repo_alias,
            );
        }

        // 4. Unknown single-word fallback -> `rime/rime-<head>`
        let mapped = if head.starts_with("rime-") {
            format!("rime/{head}")
        } else {
            format!("rime/rime-{head}")
        };
        self.resolve_remote_recipe(&mapped, None, sub_opt, args, active_catalog, is_primary)
    }
}

fn is_relative_path_ref(s: &str) -> bool {
    s == "."
        || s == ".."
        || s.starts_with("./")
        || s.starts_with("../")
        || s.starts_with(".:")
        || s.starts_with("..:")
}

fn is_pure_remote_meta_catalog_def(def: &CatalogRecipeDef) -> bool {
    if def.source.is_some() || def.install.is_some() {
        return false;
    }
    if def.catalogs.iter().any(|c| is_relative_path_ref(c.trim())) {
        return false;
    }
    if def
        .dependencies
        .iter()
        .any(|d| is_relative_path_ref(d.recipe_ref().trim()))
    {
        return false;
    }
    for step in &def.steps {
        if let RecipeStep::ShortRecipe(r) | RecipeStep::CallRecipe { recipe: r, .. } = step
            && is_relative_path_ref(r.trim())
        {
            return false;
        }
    }
    true
}

fn raw_base_for_web_base(web_base: &str) -> &str {
    let trimmed = web_base.trim_end_matches('/');
    if trimmed.contains("github.com") {
        "https://raw.githubusercontent.com"
    } else {
        trimmed
    }
}

pub struct PackageManager {
    fetcher: ArchiveFetcher,
}

impl PackageManager {
    pub fn new(network: NetworkSettings) -> Result<Self, String> {
        Ok(Self {
            fetcher: ArchiveFetcher::new(network)?,
        })
    }

    /// Lightweight pre-install inspection fetching only `catalog.toml` / `recipe.toml`
    /// without downloading the full repository archive.
    pub fn inspect_custom_spec(
        &self,
        raw_spec: &str,
        cancel: &CancelToken,
    ) -> Result<RecipeInspection, PackageError> {
        self.inspect_custom_spec_with_endpoints(
            raw_spec,
            "https://api.github.com",
            "https://raw.githubusercontent.com",
            cancel,
        )
    }

    pub fn inspect_custom_spec_with_endpoints(
        &self,
        raw_spec: &str,
        api_base: &str,
        raw_base: &str,
        cancel: &CancelToken,
    ) -> Result<RecipeInspection, PackageError> {
        if cancel.is_cancelled() {
            return Err(PackageError::Cancelled);
        }
        let entry = parse_custom_spec(raw_spec).map_err(PackageError::Message)?;
        let api_base = api_base.trim_end_matches('/');
        let raw_base = raw_base.trim_end_matches('/');

        match &entry.source {
            PackageSource::CatalogRecipe { recipe_id, args } => {
                let official = PlumCatalog::builtin_official();
                let def = official.get(recipe_id).ok_or_else(|| {
                    PackageError::Message(format!("官方名录中未找到配方 `:{recipe_id}`"))
                })?;
                let sub = InspectSubRecipe::from_catalog_def(def, args);
                let has_missing_required = sub
                    .params
                    .iter()
                    .any(|p| p.required && p.value.trim().is_empty());
                let needs_selection =
                    has_missing_required || (!sub.params.is_empty() && args.is_empty());
                let summary = format!(
                    "官方名录配方 `:{recipe_id}`{}",
                    if def.dependencies.is_empty() {
                        String::new()
                    } else {
                        format!(" · 包含 {} 项依赖", def.dependencies.len())
                    }
                );
                Ok(RecipeInspection {
                    raw_spec: raw_spec.trim().to_string(),
                    repo_label: format!(":{recipe_id}"),
                    resolved_branch: None,
                    summary,
                    needs_user_selection: needs_selection,
                    sub_recipes: vec![sub],
                    selected_recipe_index: 0,
                    catalog_recipe_id: Some(recipe_id.clone()),
                    direct_entry: Some(entry),
                    is_catalog_meta: true,
                    catalog_override_id: None,
                    catalog_override_name: None,
                })
            }
            PackageSource::GitHubRecipe {
                repo,
                branch,
                recipe_path,
                args,
            } => {
                let resolved_branch = if let Some(b) = branch {
                    b.clone()
                } else {
                    self.fetcher
                        .fetch_default_branch(api_base, repo)
                        .unwrap_or_else(|| "main".to_string())
                };
                if cancel.is_cancelled() {
                    return Err(PackageError::Cancelled);
                }

                let cat_url = format!("{raw_base}/{repo}/{resolved_branch}/catalog.toml");
                let rec_url = format!("{raw_base}/{repo}/{resolved_branch}/recipe.toml");

                let cat_raw = self.fetcher.fetch_text_optional(&cat_url).unwrap_or(None);
                let rec_raw = self.fetcher.fetch_text_optional(&rec_url).unwrap_or(None);

                let repo_catalog = cat_raw
                    .as_deref()
                    .and_then(|s| PlumCatalog::from_toml_str(s).ok());
                let root_recipe = rec_raw.as_deref().and_then(|s| parse_recipe_toml(s).ok());

                let mut sub_recipes: Vec<InspectSubRecipe> = Vec::new();
                if let Some(cat) = &repo_catalog {
                    for def in cat.selectable_user_recipes() {
                        sub_recipes.push(InspectSubRecipe::from_catalog_def(def, args));
                    }
                }

                let selected_idx = if let Some(rp) = recipe_path {
                    sub_recipes.iter().position(|r| r.id == *rp).unwrap_or(0)
                } else {
                    sub_recipes
                        .iter()
                        .position(|r| r.id == "standard")
                        .or_else(|| sub_recipes.iter().position(|r| r.id == "full"))
                        .unwrap_or(0)
                };

                let is_aggregator = root_recipe.as_ref().is_some_and(is_dev_aggregator_recipe);

                let has_explicit_sub_match = recipe_path
                    .as_deref()
                    .is_some_and(|rp| sub_recipes.iter().any(|s| s.id == rp));
                let missing_required = if has_explicit_sub_match {
                    sub_recipes.get(selected_idx).is_some_and(|s| {
                        s.params
                            .iter()
                            .any(|p| p.required && p.value.trim().is_empty())
                    })
                } else {
                    false
                };

                let needs_user_selection = (recipe_path.is_none()
                    && !sub_recipes.is_empty()
                    && (root_recipe.is_none() || is_aggregator))
                    || missing_required;

                let summary = if needs_user_selection {
                    if is_aggregator {
                        format!(
                            "检测到 Plum 2.0 源码/聚合仓库（{repo}@{resolved_branch}），请选择要安装的构建子配方与参数："
                        )
                    } else if missing_required {
                        format!("配方 `{}` 缺少必填参数，请补全后安装：", entry.name)
                    } else {
                        format!(
                            "检测到 catalog.toml 提供 {} 个子配方，请选择后安装：",
                            sub_recipes.len()
                        )
                    }
                } else if !sub_recipes.is_empty() {
                    format!(
                        "已解析 {repo}@{resolved_branch}（检测到 {} 个可选子配方）",
                        sub_recipes.len()
                    )
                } else if root_recipe.is_some() {
                    format!("已检测到 Plum 2.0 recipe.toml（{repo}@{resolved_branch}）")
                } else {
                    format!("已就绪：{repo}@{resolved_branch}（将按 Plum v1 或回退规则安装）")
                };

                let mut updated_entry = entry.clone();
                if branch.is_none()
                    && let PackageSource::GitHubRecipe {
                        branch: ref mut b, ..
                    } = updated_entry.source
                {
                    *b = Some(resolved_branch.clone());
                }

                Ok(RecipeInspection {
                    raw_spec: raw_spec.trim().to_string(),
                    repo_label: repo.clone(),
                    resolved_branch: Some(resolved_branch),
                    summary,
                    needs_user_selection,
                    sub_recipes,
                    selected_recipe_index: selected_idx,
                    direct_entry: Some(updated_entry),
                    is_catalog_meta: false,
                    catalog_recipe_id: None,
                    catalog_override_id: None,
                    catalog_override_name: None,
                })
            }
            _ => Ok(RecipeInspection {
                raw_spec: raw_spec.trim().to_string(),
                repo_label: entry.source.repo().to_string(),
                resolved_branch: None,
                summary: "已就绪".to_string(),
                needs_user_selection: false,
                sub_recipes: Vec::new(),
                selected_recipe_index: 0,
                direct_entry: Some(entry),
                is_catalog_meta: false,
                catalog_recipe_id: None,
                catalog_override_id: None,
                catalog_override_name: None,
            }),
        }
    }

    pub fn install_or_update(
        &self,
        user_dir: &Path,
        shared_dirs: &[PathBuf],
        entry: &CatalogEntry,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(ProgressUpdate),
    ) -> Result<InstallOutcome, PackageError> {
        self.install_or_update_with_endpoints(
            user_dir,
            shared_dirs,
            entry,
            "https://api.github.com",
            "https://github.com",
            cancel,
            on_progress,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn install_or_update_with_endpoints(
        &self,
        user_dir: &Path,
        shared_dirs: &[PathBuf],
        entry: &CatalogEntry,
        api_base: &str,
        web_base: &str,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(ProgressUpdate),
    ) -> Result<InstallOutcome, PackageError> {
        let mut visited = HashSet::new();
        self.install_with_deps(
            user_dir,
            shared_dirs,
            entry,
            api_base,
            web_base,
            cancel,
            on_progress,
            &mut visited,
        )
    }

    pub fn install_local_import(
        &self,
        user_dir: &Path,
        shared_dirs: &[PathBuf],
        request: &LocalImportRequest,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(ProgressUpdate),
    ) -> Result<InstallOutcome, PackageError> {
        self.install_local_import_with_endpoints(
            user_dir,
            shared_dirs,
            request,
            "https://api.github.com",
            "https://github.com",
            cancel,
            on_progress,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn install_local_import_with_endpoints(
        &self,
        user_dir: &Path,
        shared_dirs: &[PathBuf],
        request: &LocalImportRequest,
        api_base: &str,
        web_base: &str,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(ProgressUpdate),
    ) -> Result<InstallOutcome, PackageError> {
        let is_zip = validate_local_import_source(&request.source_path, user_dir)
            .map_err(PackageError::Message)?;
        if cancel.is_cancelled() {
            return Err(PackageError::Cancelled);
        }

        let pkg_id = package_id_for_local_path(&request.source_path, is_zip);
        let pkg_name = display_name_for_local_path(&request.source_path, is_zip);

        let staging_base = cache_root_dir().join("staging").join(format!(
            "{}-{}",
            sanitize_pkg_dir_name(&pkg_id),
            std::process::id()
        ));
        let guard = StagingGuard::new(staging_base).map_err(PackageError::Message)?;
        let rollback_dir = guard.dir.join("rollback");

        let source_root = if is_zip {
            on_progress(ProgressUpdate {
                phase: ProgressPhase::Extracting,
                message: format!("正在解压本地压缩包 {pkg_name}..."),
                downloaded_bytes: 0,
                total_bytes: None,
            });
            let extracted = guard.dir.join("local-src");
            ArchiveFetcher::extract_zip_to_staging_smart(
                &request.source_path,
                &extracted,
                true,
                true,
                cancel,
                &mut |done, total| {
                    on_progress(ProgressUpdate {
                        phase: ProgressPhase::Extracting,
                        message: format!("正在解压文件 ({done}/{total})..."),
                        downloaded_bytes: done as u64,
                        total_bytes: Some(total as u64),
                    });
                },
            )?;
            extracted
        } else {
            request.source_path.clone()
        };

        let has_recipe = source_root.join("recipe.toml").is_file()
            || source_root.join("catalog.toml").is_file()
            || find_recipe_file(&source_root, None).is_some();

        let (staging_files, primary_paths, patch_specs, explicit_default_patch, select_schema) =
            if request.ignore_recipe_plain_import || !has_recipe {
                on_progress(ProgressUpdate {
                    phase: ProgressPhase::Resolving,
                    message: format!("正在扫描本地配置 {pkg_name}..."),
                    downloaded_bytes: 0,
                    total_bytes: None,
                });
                let files =
                    scan_local_plain_rime_files(&source_root).map_err(PackageError::Message)?;
                let primary: Vec<String> = files.iter().map(|(_, rel)| rel.clone()).collect();
                (files, primary, Vec::new(), false, None)
            } else {
                let mut session = InstallSession {
                    fetcher: &self.fetcher,
                    user_dir,
                    shared_dirs,
                    api_base: api_base.trim_end_matches('/'),
                    web_base: web_base.trim_end_matches('/'),
                    raw_base: raw_base_for_web_base(web_base),
                    staging_root: &guard.dir,
                    cancel,
                    on_progress,
                    root_repo: None,
                    repo_cache: HashMap::new(),
                    repo_counter: 0,
                    in_progress_nodes: HashSet::new(),
                    completed_nodes: HashSet::new(),
                    plan: InstallPlan::default(),
                };
                let official = PlumCatalog::builtin_official();
                session.resolve_recipe_in_dir(
                    &source_root,
                    &source_root,
                    None,
                    request.recipe_id.as_deref(),
                    &request.args,
                    &official,
                    true,
                )?;
                let fp = session.plan.into_finalized();
                (
                    fp.staging_files,
                    fp.primary_paths,
                    fp.patch_specs,
                    fp.explicit_default_patch,
                    fp.select_schema,
                )
            };

        if cancel.is_cancelled() {
            return Err(PackageError::Cancelled);
        }
        if staging_files.is_empty() && patch_specs.is_empty() {
            return Err(PackageError::Message(
                "未在所选本地配置中找到任何可导入的 Rime 文件或补丁".to_string(),
            ));
        }

        on_progress(ProgressUpdate {
            phase: ProgressPhase::Installing,
            message: format!("正在安全导入 {pkg_name}..."),
            downloaded_bytes: 0,
            total_bytes: None,
        });

        let source_spec = PackageSource::LocalImport {
            path: request.source_path.clone(),
            is_zip,
            recipe_path: request.recipe_id.clone(),
            args: request.args.clone(),
            ignore_recipe: request.ignore_recipe_plain_import,
            overwrite_user_data: request.overwrite_user_data,
        }
        .to_source_spec();

        let mut manifest = load_manifest(user_dir).map_err(PackageError::Message)?;
        let meta = PackageMeta {
            id: pkg_id,
            name: pkg_name,
            recipe: if request.ignore_recipe_plain_import {
                "plain".to_string()
            } else {
                request
                    .recipe_id
                    .clone()
                    .unwrap_or_else(|| "local".to_string())
            },
            source_spec,
            version: chrono::Local::now().format("local-%Y%m%d").to_string(),
        };

        let all_rel_paths: Vec<String> = staging_files.iter().map(|(_, rel)| rel.clone()).collect();
        let schema_sync_paths = if primary_paths.is_empty() {
            &all_rel_paths
        } else {
            &primary_paths
        };

        let outcome = execute_install_transaction_with_options(
            user_dir,
            &rollback_dir,
            &staging_files,
            &patch_specs,
            &meta,
            &mut manifest,
            InstallOptions {
                overwrite_user_data: request.overwrite_user_data,
            },
        )
        .map_err(PackageError::Message)?;

        let has_custom_default_patch = explicit_default_patch
            || patch_specs
                .iter()
                .any(|p| p.target_file == "default.custom.yaml");

        sync_schema_list_after_install(
            user_dir,
            shared_dirs,
            schema_sync_paths,
            has_custom_default_patch,
        )
        .map_err(PackageError::Message)?;

        if let Some(sel_id) = select_schema
            && schema_file_exists(user_dir, shared_dirs, &sel_id)
        {
            let _ = save_previously_selected_schema(user_dir, &sel_id);
        }

        Ok(outcome)
    }

    #[allow(clippy::too_many_arguments)]
    fn install_with_deps(
        &self,
        user_dir: &Path,
        shared_dirs: &[PathBuf],
        entry: &CatalogEntry,
        api_base: &str,
        web_base: &str,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(ProgressUpdate),
        visited: &mut HashSet<String>,
    ) -> Result<InstallOutcome, PackageError> {
        if cancel.is_cancelled() {
            return Err(PackageError::Cancelled);
        }
        if !visited.insert(entry.id.clone()) {
            return Err(PackageError::Message(format!(
                "检测到循环依赖：{}",
                entry.id
            )));
        }

        if !entry.dependencies.is_empty() {
            let catalog = builtin_catalog();
            let manifest = load_manifest(user_dir).map_err(PackageError::Message)?;
            for &dep_id in entry.dependencies {
                if cancel.is_cancelled() {
                    return Err(PackageError::Cancelled);
                }
                let Some(dep_entry) = catalog.iter().find(|c| c.id == dep_id) else {
                    continue;
                };
                let in_manifest = manifest.packages.iter().any(|p| p.id == dep_id);
                let in_dirs = is_installed_in_dirs(user_dir, shared_dirs, dep_entry);
                if !in_manifest && !in_dirs {
                    on_progress(ProgressUpdate {
                        phase: ProgressPhase::Resolving,
                        message: format!("正在自动安装前置依赖 {}...", dep_entry.name),
                        downloaded_bytes: 0,
                        total_bytes: None,
                    });
                    self.install_with_deps(
                        user_dir,
                        shared_dirs,
                        dep_entry,
                        api_base,
                        web_base,
                        cancel,
                        on_progress,
                        visited,
                    )?;
                }
            }
        }

        self.install_single_package(
            user_dir,
            shared_dirs,
            entry,
            api_base,
            web_base,
            cancel,
            on_progress,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn install_single_package(
        &self,
        user_dir: &Path,
        shared_dirs: &[PathBuf],
        entry: &CatalogEntry,
        api_base: &str,
        web_base: &str,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(ProgressUpdate),
    ) -> Result<InstallOutcome, PackageError> {
        if cancel.is_cancelled() {
            return Err(PackageError::Cancelled);
        }

        let staging_base = cache_root_dir().join("staging").join(format!(
            "{}-{}",
            sanitize_pkg_dir_name(&entry.id),
            std::process::id()
        ));
        let guard = StagingGuard::new(staging_base).map_err(PackageError::Message)?;
        let extracted_dir = guard.dir.join("repo");
        let rollback_dir = guard.dir.join("rollback");

        let fp: FinalizedPlan = match &entry.source {
            PackageSource::GitHubRecipe {
                repo,
                branch,
                recipe_path,
                args,
            } => {
                let official = PlumCatalog::builtin_official();
                let mut session = InstallSession {
                    fetcher: &self.fetcher,
                    user_dir,
                    shared_dirs,
                    api_base: api_base.trim_end_matches('/'),
                    web_base: web_base.trim_end_matches('/'),
                    raw_base: raw_base_for_web_base(web_base),
                    staging_root: &guard.dir,
                    cancel,
                    on_progress,
                    root_repo: Some(repo.clone()),
                    repo_cache: HashMap::new(),
                    repo_counter: 0,
                    in_progress_nodes: HashSet::new(),
                    completed_nodes: HashSet::new(),
                    plan: InstallPlan::default(),
                };
                session.resolve_remote_recipe(
                    repo,
                    branch.as_deref(),
                    recipe_path.as_deref(),
                    args,
                    &official,
                    true,
                )?;
                let mut fp = session.plan.into_finalized();
                if fp.primary_version.is_none() {
                    fp.primary_version = Some(branch.clone().unwrap_or_else(|| "main".to_string()));
                }
                fp
            }
            PackageSource::CatalogRecipe { recipe_id, args } => {
                let official = PlumCatalog::builtin_official();
                let mut session = InstallSession {
                    fetcher: &self.fetcher,
                    user_dir,
                    shared_dirs,
                    api_base: api_base.trim_end_matches('/'),
                    web_base: web_base.trim_end_matches('/'),
                    raw_base: raw_base_for_web_base(web_base),
                    staging_root: &guard.dir,
                    cancel,
                    on_progress,
                    root_repo: None,
                    repo_cache: HashMap::new(),
                    repo_counter: 0,
                    in_progress_nodes: HashSet::new(),
                    completed_nodes: HashSet::new(),
                    plan: InstallPlan::default(),
                };
                let def = official.get(recipe_id).cloned().ok_or_else(|| {
                    PackageError::Message(format!("官方名录中未找到配方 `:{recipe_id}`"))
                })?;
                session.execute_catalog_def(
                    &guard.dir, &guard.dir, None, &def, args, &official, true,
                )?;
                let mut fp = session.plan.into_finalized();
                if fp.primary_version.is_none() {
                    fp.primary_version =
                        Some(chrono::Local::now().format("catalog-%Y%m%d").to_string());
                }
                fp
            }
            PackageSource::GitHubReleaseAsset {
                asset_pattern,
                install_path,
                ..
            } => {
                on_progress(ProgressUpdate {
                    phase: ProgressPhase::Resolving,
                    message: format!("正在获取 {} 远端版本信息...", entry.name),
                    downloaded_bytes: 0,
                    total_bytes: None,
                });
                let remote = self
                    .fetcher
                    .resolve_remote_info_with_bases(&entry.source, api_base, web_base)
                    .map_err(PackageError::Message)?;

                let asset_filename = if install_path.is_empty() {
                    asset_pattern.clone()
                } else {
                    install_path.clone()
                };
                let download_target = if remote.is_zip && install_path.is_empty() {
                    guard.dir.join("release.zip")
                } else {
                    extracted_dir.join(&asset_filename)
                };

                self.fetcher.download_file_streaming(
                    &remote.download_url,
                    &download_target,
                    cancel,
                    &mut |dl, total| {
                        on_progress(ProgressUpdate {
                            phase: ProgressPhase::Downloading,
                            message: format!("正在下载 {}...", entry.name),
                            downloaded_bytes: dl,
                            total_bytes: total,
                        });
                    },
                )?;

                if remote.is_zip && install_path.is_empty() {
                    ArchiveFetcher::extract_zip_to_staging(
                        &download_target,
                        &extracted_dir,
                        false,
                        cancel,
                        &mut |done, total| {
                            on_progress(ProgressUpdate {
                                phase: ProgressPhase::Extracting,
                                message: format!("正在解压资产 ({done}/{total})..."),
                                downloaded_bytes: done as u64,
                                total_bytes: Some(total as u64),
                            });
                        },
                    )?;
                    let files =
                        fallback_scan_rime_files(&extracted_dir).map_err(PackageError::Message)?;
                    let primary: Vec<String> = files.iter().map(|(_, r)| r.clone()).collect();
                    FinalizedPlan {
                        staging_files: files,
                        primary_paths: primary,
                        patch_specs: Vec::new(),
                        explicit_default_patch: false,
                        select_schema: None,
                        primary_version: Some(remote.version),
                    }
                } else {
                    let clean_rel =
                        normalize_rel_path(&asset_filename).map_err(PackageError::Message)?;
                    FinalizedPlan {
                        staging_files: vec![(download_target, clean_rel.clone())],
                        primary_paths: vec![clean_rel],
                        patch_specs: Vec::new(),
                        explicit_default_patch: false,
                        select_schema: None,
                        primary_version: Some(remote.version),
                    }
                }
            }
            PackageSource::LocalImport {
                path,
                is_zip,
                recipe_path,
                args,
                ignore_recipe,
                overwrite_user_data,
            } => {
                let req = LocalImportRequest {
                    source_path: path.clone(),
                    is_zip: *is_zip,
                    recipe_id: recipe_path.clone(),
                    args: args.clone(),
                    ignore_recipe_plain_import: *ignore_recipe,
                    overwrite_user_data: *overwrite_user_data,
                };
                return self.install_local_import_with_endpoints(
                    user_dir,
                    shared_dirs,
                    &req,
                    api_base,
                    web_base,
                    cancel,
                    on_progress,
                );
            }
        };

        let FinalizedPlan {
            staging_files,
            primary_paths,
            patch_specs,
            explicit_default_patch,
            select_schema,
            primary_version,
        } = fp;
        let version = primary_version.unwrap_or_else(|| "latest".to_string());

        if cancel.is_cancelled() {
            return Err(PackageError::Cancelled);
        }

        if staging_files.is_empty() && patch_specs.is_empty() {
            return Err(PackageError::Message(format!(
                "配方 `{}` 未匹配到任何可安装文件或配置补丁",
                entry.name
            )));
        }

        on_progress(ProgressUpdate {
            phase: ProgressPhase::Installing,
            message: format!("正在安全写入文件并校验配置 ({})...", entry.name),
            downloaded_bytes: 0,
            total_bytes: None,
        });

        let mut manifest = load_manifest(user_dir).map_err(PackageError::Message)?;
        let meta = PackageMeta {
            id: entry.id.clone(),
            name: entry.name.clone(),
            recipe: entry.source.recipe_label(),
            source_spec: entry.source.to_source_spec(),
            version,
        };

        let all_rel_paths: Vec<String> = staging_files.iter().map(|(_, rel)| rel.clone()).collect();
        let schema_sync_paths = if primary_paths.is_empty() {
            &all_rel_paths
        } else {
            &primary_paths
        };
        let has_custom_default_patch = explicit_default_patch
            || patch_specs
                .iter()
                .any(|p| p.target_file == "default.custom.yaml");

        let outcome = execute_install_transaction_with_options(
            user_dir,
            &rollback_dir,
            &staging_files,
            &patch_specs,
            &meta,
            &mut manifest,
            InstallOptions::default(),
        )
        .map_err(PackageError::Message)?;

        sync_schema_list_after_install(
            user_dir,
            shared_dirs,
            schema_sync_paths,
            has_custom_default_patch,
        )
        .map_err(PackageError::Message)?;

        if let Some(sel_id) = select_schema
            && schema_file_exists(user_dir, shared_dirs, &sel_id)
        {
            let _ = save_previously_selected_schema(user_dir, &sel_id);
        }

        Ok(outcome)
    }

    /// Uninstalls a managed package locally without requiring network/proxy initialization.
    pub fn uninstall_package(
        user_dir: &Path,
        shared_dirs: &[PathBuf],
        pkg_id: &str,
    ) -> Result<UninstallOutcome, String> {
        let mut manifest = load_manifest(user_dir)?;
        let outcome = execute_uninstall_transaction(user_dir, pkg_id, &mut manifest)?;
        sync_schema_list_after_uninstall(user_dir, shared_dirs)?;
        Ok(outcome)
    }

    #[allow(dead_code)]
    pub fn uninstall(
        &self,
        user_dir: &Path,
        shared_dirs: &[PathBuf],
        pkg_id: &str,
    ) -> Result<UninstallOutcome, String> {
        Self::uninstall_package(user_dir, shared_dirs, pkg_id)
    }

    pub fn check_updates(
        &self,
        user_dir: &Path,
        cancel: &CancelToken,
    ) -> Result<HashMap<String, String>, PackageError> {
        self.check_updates_with_endpoints(
            user_dir,
            "https://api.github.com",
            "https://github.com",
            cancel,
        )
    }

    pub fn check_updates_with_endpoints(
        &self,
        user_dir: &Path,
        api_base: &str,
        web_base: &str,
        cancel: &CancelToken,
    ) -> Result<HashMap<String, String>, PackageError> {
        let manifest = load_manifest(user_dir).map_err(PackageError::Message)?;
        if manifest.packages.is_empty() {
            return Ok(HashMap::new());
        }

        #[derive(Hash, PartialEq, Eq)]
        enum RemoteQueryKey {
            Recipe {
                repo: String,
                branch: Option<String>,
            },
            Release {
                repo: String,
                release_tag: Option<String>,
                asset_pattern: String,
            },
        }

        struct QueryTask {
            source: PackageSource,
            pkg_ids: Vec<String>,
        }

        let mut tasks: Vec<QueryTask> = Vec::new();
        let mut key_to_idx: HashMap<RemoteQueryKey, usize> = HashMap::new();

        for pkg in manifest.packages {
            if cancel.is_cancelled() {
                return Err(PackageError::Cancelled);
            }
            let Ok(src) = source_from_spec(&pkg.source_spec) else {
                continue;
            };
            let key = match &src {
                PackageSource::GitHubRecipe { repo, branch, .. } => RemoteQueryKey::Recipe {
                    repo: repo.clone(),
                    branch: branch.clone(),
                },
                PackageSource::GitHubReleaseAsset {
                    repo,
                    release_tag,
                    asset_pattern,
                    ..
                } => RemoteQueryKey::Release {
                    repo: repo.clone(),
                    release_tag: release_tag.clone(),
                    asset_pattern: asset_pattern.clone(),
                },
                PackageSource::LocalImport { .. } | PackageSource::CatalogRecipe { .. } => {
                    continue;
                }
            };
            if let Some(&idx) = key_to_idx.get(&key) {
                tasks[idx].pkg_ids.push(pkg.id);
            } else {
                let idx = tasks.len();
                key_to_idx.insert(key, idx);
                tasks.push(QueryTask {
                    source: src,
                    pkg_ids: vec![pkg.id],
                });
            }
        }

        if tasks.is_empty() {
            return Ok(HashMap::new());
        }

        let cursor = AtomicUsize::new(0);
        let versions = Mutex::new(HashMap::new());
        let worker_count = tasks.len().min(4);

        std::thread::scope(|s| {
            for _ in 0..worker_count {
                s.spawn(|| {
                    loop {
                        if cancel.is_cancelled() {
                            break;
                        }
                        let idx = cursor.fetch_add(1, Ordering::Relaxed);
                        let Some(task) = tasks.get(idx) else {
                            break;
                        };
                        if let Ok(info) = self.fetcher.resolve_remote_info_with_bases(
                            &task.source,
                            api_base,
                            web_base,
                        ) && let Ok(mut guard) = versions.lock()
                        {
                            for id in &task.pkg_ids {
                                guard.insert(id.clone(), info.version.clone());
                            }
                        }
                    }
                });
            }
        });

        if cancel.is_cancelled() {
            return Err(PackageError::Cancelled);
        }

        Ok(versions.into_inner().unwrap_or_default())
    }
}

/// Rebuilds a `CatalogEntry` from an inspected sub-recipe choice and user-edited parameter values.
pub fn build_entry_from_inspection(
    insp: &RecipeInspection,
    sub_index: usize,
    param_values: &[InspectParamOption],
) -> Result<CatalogEntry, String> {
    let mut args = Vec::new();
    for p in param_values {
        let val = p.value.trim();
        if p.required && val.is_empty() {
            return Err(format!("请填写必填参数 `{}`", p.name));
        }
        if !val.is_empty() {
            args.push((p.name.clone(), val.to_string()));
        }
    }

    if insp.is_catalog_meta
        && let Some(cat_id) = &insp.catalog_recipe_id
    {
        let mut entry = insp.direct_entry.clone().unwrap_or_else(|| CatalogEntry {
            id: format!("catalog:{cat_id}"),
            name: format!(":{cat_id}"),
            category: "官方配方集".to_string(),
            description: String::new(),
            source: PackageSource::CatalogRecipe {
                recipe_id: cat_id.clone(),
                args: Vec::new(),
            },
            detect_markers: &[],
            dependencies: &[],
            is_base_distribution: false,
            interactive_inspect: false,
        });
        entry.source = PackageSource::CatalogRecipe {
            recipe_id: cat_id.clone(),
            args,
        };
        if let Some(ov_id) = &insp.catalog_override_id {
            entry.id = ov_id.clone();
        }
        if let Some(ov_name) = &insp.catalog_override_name {
            entry.name = ov_name.clone();
        }
        return Ok(entry);
    }

    if let Some(sub) = insp.sub_recipes.get(sub_index) {
        let repo = insp.repo_label.clone();
        let branch = insp.resolved_branch.clone();
        let variant_suffix = args
            .iter()
            .find(|(k, _)| k == "variant")
            .map(|(_, v)| format!(":{v}"))
            .unwrap_or_default();
        let id = insp
            .catalog_override_id
            .clone()
            .unwrap_or_else(|| format!("{repo}:{}{variant_suffix}", sub.id));
        let name = insp
            .catalog_override_name
            .clone()
            .unwrap_or_else(|| format!("{repo} ({})", sub.id));
        return Ok(CatalogEntry {
            id,
            name,
            category: if insp.catalog_override_id.is_some() {
                "综合方案".to_string()
            } else {
                "自定义配方".to_string()
            },
            description: if sub.description.is_empty() {
                format!("通过 plum 2.0 配方 `{repo}:{}` 安装", sub.id)
            } else {
                sub.description.clone()
            },
            source: PackageSource::GitHubRecipe {
                repo,
                branch,
                recipe_path: Some(sub.id.clone()),
                args,
            },
            detect_markers: &[],
            dependencies: &[],
            is_base_distribution: false,
            interactive_inspect: false,
        });
    }

    let mut entry = insp
        .direct_entry
        .clone()
        .ok_or_else(|| "未生成有效的安装条目".to_string())?;
    if let Some(ov_id) = &insp.catalog_override_id {
        entry.id = ov_id.clone();
    }
    if let Some(ov_name) = &insp.catalog_override_name {
        entry.name = ov_name.clone();
    }
    Ok(entry)
}

fn collect_valid_schemas(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
    configured_list: &[String],
    extra_schemas: &[String],
    allow_aux_fallback: bool,
) -> Vec<String> {
    let mut valid_list: Vec<String> = Vec::new();
    for id in configured_list {
        if schema_file_exists(user_dir, shared_dirs, id) && !valid_list.contains(id) {
            valid_list.push(id.clone());
        }
    }
    for id in extra_schemas {
        if schema_file_exists(user_dir, shared_dirs, id) && !valid_list.contains(id) {
            valid_list.push(id.clone());
        }
    }
    if valid_list.is_empty() {
        let scanned = scan_schemas(user_dir, shared_dirs, &[]);
        for entry in &scanned {
            if !is_auxiliary_schema(&entry.schema_id) && !valid_list.contains(&entry.schema_id) {
                valid_list.push(entry.schema_id.clone());
            }
        }
        if allow_aux_fallback && valid_list.is_empty() {
            for entry in &scanned {
                if !valid_list.contains(&entry.schema_id) {
                    valid_list.push(entry.schema_id.clone());
                }
            }
        }
    }
    valid_list
}

fn sync_schema_list_after_install(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
    installed_rel_paths: &[String],
    has_custom_default_patch: bool,
) -> Result<(), String> {
    let mut newly_installed_schemas: Vec<String> = Vec::new();
    for rel in installed_rel_paths {
        if !rel.contains('/') && rel.ends_with(".schema.yaml") {
            let schema_id = rel.trim_end_matches(".schema.yaml");
            if !schema_id.is_empty() && !is_auxiliary_schema(schema_id) {
                newly_installed_schemas.push(schema_id.to_string());
            }
        }
    }

    let effective = load_effective_config(user_dir, shared_dirs);
    let has_ghost_schema = effective
        .schema_list
        .iter()
        .any(|id| !schema_file_exists(user_dir, shared_dirs, id));
    let installs_default_yaml = installed_rel_paths.iter().any(|p| p == "default.yaml");
    let has_unregistered_new_schema = !has_custom_default_patch
        && !installs_default_yaml
        && newly_installed_schemas
            .iter()
            .any(|id| !effective.schema_list.contains(id));

    if !has_ghost_schema && !has_unregistered_new_schema {
        return Ok(());
    }

    let extra = if !has_custom_default_patch && !installs_default_yaml {
        newly_installed_schemas.as_slice()
    } else {
        &[]
    };
    let valid_list =
        collect_valid_schemas(user_dir, shared_dirs, &effective.schema_list, extra, false);

    if !valid_list.is_empty() {
        save_sanitized_schema_list(user_dir, &valid_list)?;
    }
    Ok(())
}

fn sync_schema_list_after_uninstall(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
) -> Result<(), String> {
    let effective = load_effective_config(user_dir, shared_dirs);
    let has_missing_in_list = effective
        .schema_list
        .iter()
        .any(|id| !schema_file_exists(user_dir, shared_dirs, id));

    let valid_list =
        collect_valid_schemas(user_dir, shared_dirs, &effective.schema_list, &[], true);

    if has_missing_in_list && !valid_list.is_empty() {
        save_sanitized_schema_list(user_dir, &valid_list)?;
    }

    if !effective.active_schema.is_empty()
        && !schema_file_exists(user_dir, shared_dirs, &effective.active_schema)
        && let Some(fallback) = valid_list.first()
    {
        let _ = save_previously_selected_schema(user_dir, fallback);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::packages::manifest::{PackageManifest, sha256_file};
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use zip::write::SimpleFileOptions;

    #[derive(Clone, Default)]
    struct MockServerState {
        commit_sha: String,
        commit_date: String,
        zip_bytes: Vec<u8>,
        gram_bytes: Vec<u8>,
        commit_requests: usize,
    }

    fn build_test_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();
            for (name, data) in entries {
                zw.start_file(*name, opts).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
        }
        buf.into_inner()
    }

    fn start_mock_server(
        state: Arc<Mutex<MockServerState>>,
    ) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();

        let handle = thread::spawn(move || {
            while !stop_flag.load(std::sync::atomic::Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let mut reader = BufReader::new(stream.try_clone().unwrap());
                        let mut req_line = String::new();
                        if reader.read_line(&mut req_line).is_err() {
                            continue;
                        }
                        let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                                break;
                            }
                        }
                        let st = {
                            let mut guard = state.lock().unwrap();
                            if path.starts_with("/repos/") && path.contains("/commits/") {
                                guard.commit_requests += 1;
                            }
                            guard.clone()
                        };
                        let (status, ctype, body): (&str, &str, Vec<u8>) = if path
                            .starts_with("/repos/")
                            && path.contains("/commits/")
                        {
                            let json = format!(
                                r#"{{"sha":"{}","commit":{{"committer":{{"date":"{}T10:00:00Z"}}}}}}"#,
                                st.commit_sha, st.commit_date
                            );
                            ("200 OK", "application/json", json.into_bytes())
                        } else if path.ends_with(".zip") {
                            ("200 OK", "application/zip", st.zip_bytes)
                        } else if path.ends_with(".gram") {
                            ("200 OK", "application/octet-stream", st.gram_bytes)
                        } else {
                            ("404 Not Found", "text/plain", b"not found".to_vec())
                        };
                        let header = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(&body);
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        (format!("http://{addr}"), stop, handle)
    }

    #[test]
    fn end_to_end_install_upgrade_preserve_and_uninstall() {
        let tmp = std::env::temp_dir().join("rime_desktop_pkg_e2e_test");
        let _ = fs::remove_dir_all(&tmp);
        let user_dir = tmp.join("user");
        fs::create_dir_all(&user_dir).unwrap();

        let state = Arc::new(Mutex::new(MockServerState::default()));
        let (base_url, stop, handle) = start_mock_server(state.clone());

        let v1_recipe = format!(
            r#"
recipe:
  Rx: all
  args:
    - schema=rime_ice
download_files:
  - model.gram::{base_url}/assets/model.gram
install_files: >-
  cn_dicts/*.*
  rime_ice.schema.yaml
  legacy_only.yaml
  custom_phrase.txt
  model.gram
patch_files:
  default.custom.yaml:
    schema_list/@next:
      schema: rime_ice
"#
        );

        let v1_zip = build_test_zip(&[
            ("rime-ice-main/recipe.yaml", v1_recipe.as_bytes()),
            (
                "rime-ice-main/rime_ice.schema.yaml",
                b"schema:\n  schema_id: rime_ice\n",
            ),
            ("rime-ice-main/legacy_only.yaml", b"old_v1"),
            ("rime-ice-main/cn_dicts/base.dict.yaml", b"dict_v1"),
            ("rime-ice-main/custom_phrase.txt", b"phrase_v1"),
        ]);

        {
            let mut st = state.lock().unwrap();
            st.commit_sha = "1111111abcdef".into();
            st.commit_date = "2026-03-01".into();
            st.zip_bytes = v1_zip;
            st.gram_bytes = b"GRAM_DATA_V1".to_vec();
        }

        let mgr = PackageManager::new(NetworkSettings::default()).unwrap();
        let entry = CatalogEntry {
            id: "iDvel/rime-ice".into(),
            name: "雾凇拼音".into(),
            category: "综合方案".into(),
            description: "test".into(),
            source: PackageSource::GitHubRecipe {
                repo: "iDvel/rime-ice".into(),
                branch: Some("main".into()),
                recipe_path: None,
                args: vec![],
            },
            detect_markers: &[],
            dependencies: &[],
            is_base_distribution: false,
            interactive_inspect: false,
        };

        let cancel = CancelToken::new();
        let out1 = mgr
            .install_or_update_with_endpoints(
                &user_dir,
                &[],
                &entry,
                &base_url,
                &base_url,
                &cancel,
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(out1.installed_count, 5);
        assert_eq!(out1.version, "2026-03-01 (1111111)");
        assert!(user_dir.join("model.gram").is_file());
        assert!(user_dir.join("default.custom.yaml").is_file());
        let manifest = load_manifest(&user_dir).unwrap();
        assert_eq!(manifest.packages.len(), 1);
        assert_eq!(manifest.packages[0].files.len(), 5);

        // User edits custom_phrase.txt AND edits cn_dicts/base.dict.yaml
        fs::write(user_dir.join("custom_phrase.txt"), b"my_personal_phrase").unwrap();
        fs::write(
            user_dir.join("cn_dicts/base.dict.yaml"),
            b"user_tweaked_dict",
        )
        .unwrap();

        // Prepare v2: drops legacy_only.yaml, updates rime_ice.schema.yaml & base.dict.yaml & custom_phrase.txt
        let v2_recipe = r#"
recipe:
  Rx: all
install_files: >-
  cn_dicts/*.*
  rime_ice.schema.yaml
  custom_phrase.txt
"#;
        let v2_zip = build_test_zip(&[
            ("rime-ice-main/recipe.yaml", v2_recipe.as_bytes()),
            (
                "rime-ice-main/rime_ice.schema.yaml",
                b"schema:\n  schema_id: rime_ice\n  version: 2\n",
            ),
            ("rime-ice-main/cn_dicts/base.dict.yaml", b"dict_v2"),
            ("rime-ice-main/custom_phrase.txt", b"phrase_v2"),
        ]);
        {
            let mut st = state.lock().unwrap();
            st.commit_sha = "2222222abcdef".into();
            st.commit_date = "2026-04-01".into();
            st.zip_bytes = v2_zip;
        }

        let out2 = mgr
            .install_or_update_with_endpoints(
                &user_dir,
                &[],
                &entry,
                &base_url,
                &base_url,
                &cancel,
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(out2.version, "2026-04-01 (2222222)");
        assert_eq!(out2.preserved_files, vec!["custom_phrase.txt"]);
        assert_eq!(out2.backed_up_files, vec!["cn_dicts/base.dict.yaml"]);
        assert!(
            out2.removed_orphans
                .contains(&"legacy_only.yaml".to_string())
        );
        // custom_phrase.txt stays untouched!
        assert_eq!(
            fs::read_to_string(user_dir.join("custom_phrase.txt")).unwrap(),
            "my_personal_phrase"
        );
        // legacy_only.yaml removed!
        assert!(!user_dir.join("legacy_only.yaml").exists());
        // schema updated!
        assert!(
            fs::read_to_string(user_dir.join("rime_ice.schema.yaml"))
                .unwrap()
                .contains("version: 2")
        );

        // Install a second package sharing cn_dicts/base.dict.yaml
        let mut second_manifest = load_manifest(&user_dir).unwrap();
        let base_sha = sha256_file(&user_dir.join("cn_dicts/base.dict.yaml")).unwrap();
        second_manifest
            .packages
            .push(crate::core::packages::manifest::InstalledPackage {
                id: "other/pkg".into(),
                name: "other".into(),
                recipe: "all".into(),
                source_spec: "other/pkg".into(),
                version: "1".into(),
                installed_at: "2026-04-01".into(),
                files: vec![crate::core::packages::manifest::InstalledFileRecord {
                    path: "cn_dicts/base.dict.yaml".into(),
                    sha256: base_sha,
                    preserve_if_modified: false,
                }],
                patched_files: vec![],
            });
        crate::core::packages::manifest::save_manifest(&user_dir, &second_manifest).unwrap();

        // Uninstall primary package -> shared base.dict.yaml & user-modified custom_phrase.txt stay!
        let uninst = mgr.uninstall(&user_dir, &[], "iDvel/rime-ice").unwrap();
        assert_eq!(uninst.removed_count, 1); // rime_ice.schema.yaml
        assert!(!user_dir.join("rime_ice.schema.yaml").exists());
        assert!(user_dir.join("cn_dicts/base.dict.yaml").is_file());
        assert!(user_dir.join("custom_phrase.txt").is_file());

        // Test cancellation
        cancel.cancel();
        let cancelled = mgr.install_or_update_with_endpoints(
            &user_dir,
            &[],
            &entry,
            &base_url,
            &base_url,
            &cancel,
            &mut |_| {},
        );
        assert!(matches!(cancelled, Err(PackageError::Cancelled)));

        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = handle.join();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn install_prunes_missing_shared_schemas_and_registers_new_schema() {
        let tmp = std::env::temp_dir().join("rime_desktop_prune_ghost_schemas_test");
        let _ = fs::remove_dir_all(&tmp);
        let user_dir = tmp.join("user");
        let shared_dir = tmp.join("shared");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&shared_dir).unwrap();

        // Simulate Debian/Ubuntu rime-prelude default.yaml referencing missing schemas
        fs::write(
            shared_dir.join("default.yaml"),
            r#"
schema_list:
  - schema: luna_pinyin
  - schema: bopomofo
  - schema: stroke
"#,
        )
        .unwrap();
        fs::write(
            shared_dir.join("stroke.schema.yaml"),
            "schema:\n  schema_id: stroke\n",
        )
        .unwrap();

        let state = Arc::new(Mutex::new(MockServerState {
            commit_sha: "abcdef123456".into(),
            commit_date: "2026-05-01".into(),
            zip_bytes: build_test_zip(&[(
                "rime-double-pinyin-master/double_pinyin_flypy.schema.yaml",
                b"schema:\n  schema_id: double_pinyin_flypy\n",
            )]),
            gram_bytes: vec![],
            ..Default::default()
        }));
        let (base_url, stop, handle) = start_mock_server(state);

        let mgr = PackageManager::new(NetworkSettings::default()).unwrap();
        let entry = CatalogEntry {
            id: "rime/rime-double-pinyin".into(),
            name: "双拼方案集".into(),
            category: "官方方案".into(),
            description: "test".into(),
            source: PackageSource::GitHubRecipe {
                repo: "rime/rime-double-pinyin".into(),
                branch: Some("master".into()),
                recipe_path: None,
                args: vec![],
            },
            detect_markers: &[],
            dependencies: &[],
            is_base_distribution: false,
            interactive_inspect: false,
        };

        let cancel = CancelToken::new();
        mgr.install_or_update_with_endpoints(
            &user_dir,
            std::slice::from_ref(&shared_dir),
            &entry,
            &base_url,
            &base_url,
            &cancel,
            &mut |_| {},
        )
        .unwrap();

        let effective = load_effective_config(&user_dir, std::slice::from_ref(&shared_dir));
        assert_eq!(
            effective.schema_list,
            vec!["stroke".to_string(), "double_pinyin_flypy".to_string()]
        );

        // Uninstalling double-pinyin removes double_pinyin_flypy.schema.yaml and prunes it from schema_list
        let uninst = mgr
            .uninstall(
                &user_dir,
                std::slice::from_ref(&shared_dir),
                "rime/rime-double-pinyin",
            )
            .unwrap();
        assert_eq!(uninst.removed_count, 1);
        assert!(!user_dir.join("double_pinyin_flypy.schema.yaml").exists());
        let after_uninstall = load_effective_config(&user_dir, &[shared_dir]);
        assert_eq!(after_uninstall.schema_list, vec!["stroke".to_string()]);

        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = handle.join();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn transaction_rolls_back_on_failure() {
        let tmp = std::env::temp_dir().join("rime_desktop_rollback_test");
        let _ = fs::remove_dir_all(&tmp);
        let user_dir = tmp.join("user");
        let staging = tmp.join("staging");
        let rollback = tmp.join("rollback");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&staging).unwrap();

        // Existing file that should remain intact after rollback
        fs::write(user_dir.join("existing.yaml"), "original_content").unwrap();
        // Blocking directory at target file path to force failure mid-transaction
        fs::create_dir_all(user_dir.join("conflict.yaml")).unwrap();

        fs::write(staging.join("new_file.yaml"), "new_data").unwrap();
        fs::write(staging.join("existing.yaml"), "new_existing").unwrap();
        fs::write(staging.join("conflict.yaml"), "cannot_overwrite_dir").unwrap();

        let mut manifest = PackageManifest::default();
        let meta = PackageMeta {
            id: "test/pkg".into(),
            name: "test".into(),
            recipe: "all".into(),
            source_spec: "test/pkg".into(),
            version: "1".into(),
        };
        let files = vec![
            (staging.join("new_file.yaml"), "new_file.yaml".to_string()),
            (staging.join("existing.yaml"), "existing.yaml".to_string()),
            (staging.join("conflict.yaml"), "conflict.yaml".to_string()),
        ];

        let res = crate::core::packages::transaction::execute_install_transaction(
            &user_dir,
            &rollback,
            &files,
            &[],
            &meta,
            &mut manifest,
        );
        assert!(res.is_err());
        assert!(!user_dir.join("new_file.yaml").exists());
        assert_eq!(
            fs::read_to_string(user_dir.join("existing.yaml")).unwrap(),
            "original_content"
        );
        assert!(manifest.packages.is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn offline_uninstall_does_not_require_network_config() {
        let tmp = std::env::temp_dir().join("rime_desktop_offline_uninstall_test");
        let _ = fs::remove_dir_all(&tmp);
        let user_dir = tmp.join("user");
        fs::create_dir_all(&user_dir).unwrap();
        let target_file = user_dir.join("sample.schema.yaml");
        fs::write(&target_file, "schema:\n  schema_id: sample\n").unwrap();
        let sha = sha256_file(&target_file).unwrap();

        let manifest = PackageManifest {
            packages: vec![crate::core::packages::manifest::InstalledPackage {
                id: "test/offline".into(),
                name: "offline".into(),
                recipe: "all".into(),
                source_spec: "test/offline".into(),
                version: "1".into(),
                installed_at: "2026-04-01".into(),
                files: vec![crate::core::packages::manifest::InstalledFileRecord {
                    path: "sample.schema.yaml".into(),
                    sha256: sha,
                    preserve_if_modified: false,
                }],
                patched_files: vec![],
            }],
        };
        crate::core::packages::manifest::save_manifest(&user_dir, &manifest).unwrap();

        let out = PackageManager::uninstall_package(&user_dir, &[], "test/offline").unwrap();
        assert_eq!(out.removed_count, 1);
        assert!(!target_file.exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn check_updates_deduplicates_shared_repo_requests() {
        let tmp = std::env::temp_dir().join("rime_desktop_dedup_updates_test");
        let _ = fs::remove_dir_all(&tmp);
        let user_dir = tmp.join("user");
        fs::create_dir_all(&user_dir).unwrap();

        let state = Arc::new(Mutex::new(MockServerState {
            commit_sha: "abc1234deadbeef".into(),
            commit_date: "2026-06-01".into(),
            ..Default::default()
        }));
        let (base_url, stop, handle) = start_mock_server(state.clone());

        let manifest = PackageManifest {
            packages: vec![
                crate::core::packages::manifest::InstalledPackage {
                    id: "iDvel/rime-ice".into(),
                    name: "雾凇拼音".into(),
                    recipe: "all".into(),
                    source_spec: "iDvel/rime-ice@main".into(),
                    version: "old".into(),
                    installed_at: "2026-01-01".into(),
                    files: vec![],
                    patched_files: vec![],
                },
                crate::core::packages::manifest::InstalledPackage {
                    id: "iDvel/rime-ice:others/recipes/cn_dicts".into(),
                    name: "雾凇词库".into(),
                    recipe: "others/recipes/cn_dicts".into(),
                    source_spec: "iDvel/rime-ice@main:others/recipes/cn_dicts".into(),
                    version: "old".into(),
                    installed_at: "2026-01-01".into(),
                    files: vec![],
                    patched_files: vec![],
                },
            ],
        };
        crate::core::packages::manifest::save_manifest(&user_dir, &manifest).unwrap();

        let mgr = PackageManager::new(NetworkSettings::default()).unwrap();
        let cancel = CancelToken::new();
        let versions = mgr
            .check_updates_with_endpoints(&user_dir, &base_url, &base_url, &cancel)
            .unwrap();

        assert_eq!(
            versions.get("iDvel/rime-ice").map(String::as_str),
            Some("2026-06-01 (abc1234)")
        );
        assert_eq!(
            versions
                .get("iDvel/rime-ice:others/recipes/cn_dicts")
                .map(String::as_str),
            Some("2026-06-01 (abc1234)")
        );
        assert_eq!(state.lock().unwrap().commit_requests, 1);

        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = handle.join();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn plum2_inspect_and_end_to_end_moran_redirect_and_local_deps() {
        let tmp = std::env::temp_dir().join("rime_desktop_plum2_moran_e2e_test");
        let _ = fs::remove_dir_all(&tmp);
        let user_dir = tmp.join("user");
        let shared_dir = tmp.join("shared");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&shared_dir).unwrap();

        // Pre-satisfy `stroke` and `prelude` in shared_dir so Plum 2.0 skips downloading them.
        for f in [
            "default.yaml",
            "key_bindings.yaml",
            "punctuation.yaml",
            "symbols.yaml",
            "stroke.schema.yaml",
            "stroke.dict.yaml",
        ] {
            fs::write(shared_dir.join(f), "shared").unwrap();
        }

        let main_catalog = r#"
[recipes.moran-hans]
source = "rimeinn/rime-moran@simp"

[recipes.standard]
name = "标准安装"
description = "魔然标准版"
dependencies = [
  "moran-{variant}:standard",
  "octagram-{variant}",
  "stroke",
]
[recipes.standard.params]
variant = { default = "hant", values = ["hant", "hans"] }
"#;
        let main_recipe = r#"
[recipe]
id = "rime-moran"
[install]
exclude = ["**"]
"#;
        let main_zip = build_test_zip(&[
            ("rime-moran-main/catalog.toml", main_catalog.as_bytes()),
            ("rime-moran-main/recipe.toml", main_recipe.as_bytes()),
        ]);

        let simp_catalog = r#"
[recipes.standard.install]
source = ["moran.schema.yaml", "moran_reverse.schema.yaml"]
assets = ["lua/**", "moran_custom_phrases.txt"]
"#;
        let simp_zip = build_test_zip(&[
            ("rime-moran-simp/catalog.toml", simp_catalog.as_bytes()),
            (
                "rime-moran-simp/moran.schema.yaml",
                b"schema:\n  schema_id: moran\n  name: Moran\n",
            ),
            (
                "rime-moran-simp/moran_reverse.schema.yaml",
                b"schema:\n  schema_id: moran_reverse\n",
            ),
            ("rime-moran-simp/lua/moran.lua", b"-- lua"),
            ("rime-moran-simp/moran_custom_phrases.txt", b"phrase"),
        ]);

        let oct_hans_zip = build_test_zip(&[(
            "rime-octagram-data-hans/zh-hans-t-essay-bgw.gram",
            b"GRAM_HANS",
        )]);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();

        let main_zip_hits = Arc::new(AtomicUsize::new(0));
        let main_zip_hits_srv = main_zip_hits.clone();
        let main_zip_c = main_zip.clone();
        let simp_zip_c = simp_zip.clone();
        let oct_zip_c = oct_hans_zip.clone();
        let cat_c = main_catalog.as_bytes().to_vec();
        let rec_c = main_recipe.as_bytes().to_vec();

        let handle = thread::spawn(move || {
            while !stop_flag.load(std::sync::atomic::Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let mut reader = BufReader::new(stream.try_clone().unwrap());
                        let mut req_line = String::new();
                        if reader.read_line(&mut req_line).is_err() {
                            continue;
                        }
                        let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                                break;
                            }
                        }
                        let (status, ctype, body): (&str, &str, Vec<u8>) = match path {
                            "/repos/rimeinn/rime-moran" => (
                                "200 OK",
                                "application/json",
                                br#"{"default_branch":"main"}"#.to_vec(),
                            ),
                            p if p.starts_with("/repos/") && p.contains("/commits/") => (
                                "200 OK",
                                "application/json",
                                br#"{"sha":"deadbeef1234","commit":{"committer":{"date":"2026-12-25T10:00:00Z"}}}"#.to_vec(),
                            ),
                            "/rimeinn/rime-moran/main/catalog.toml" => {
                                ("200 OK", "text/plain", cat_c.clone())
                            }
                            "/rimeinn/rime-moran/main/recipe.toml" => {
                                ("200 OK", "text/plain", rec_c.clone())
                            }
                            "/rimeinn/rime-moran/archive/refs/heads/main.zip" => {
                                main_zip_hits_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                ("200 OK", "application/zip", main_zip_c.clone())
                            }
                            "/rimeinn/rime-moran/archive/refs/heads/simp.zip" => {
                                ("200 OK", "application/zip", simp_zip_c.clone())
                            }
                            "/lotem/rime-octagram-data/archive/refs/heads/hans.zip" => {
                                ("200 OK", "application/zip", oct_zip_c.clone())
                            }
                            _ => ("404 Not Found", "text/plain", b"not found".to_vec()),
                        };
                        let header = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(&body);
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let base_url = format!("http://{addr}");
        let mgr = PackageManager::new(NetworkSettings::default()).unwrap();
        let cancel = CancelToken::new();

        // 1. Lightweight inspection detects aggregator repo and offers `standard` + `variant`.
        let mut insp = mgr
            .inspect_custom_spec_with_endpoints("rimeinn/rime-moran", &base_url, &base_url, &cancel)
            .unwrap();
        assert!(insp.needs_user_selection);
        assert_eq!(insp.sub_recipes.len(), 1);
        assert_eq!(insp.sub_recipes[0].id, "standard");

        // Simulate built-in catalog install keeping the catalog ID.
        insp.catalog_override_id = Some("rimeinn/rime-moran".into());
        insp.catalog_override_name = Some("魔然（自然码音形）".into());

        let mut params = insp.sub_recipes[0].params.clone();
        params[0].value = "hans".into();
        let entry = build_entry_from_inspection(&insp, 0, &params).unwrap();
        assert_eq!(entry.id, "rimeinn/rime-moran");
        assert_eq!(entry.name, "魔然（自然码音形）");

        // 2. End-to-end install redirects main:standard -> simp:standard + octagram-hans, skipping stroke and main.zip.
        let out = mgr
            .install_or_update_with_endpoints(
                &user_dir,
                std::slice::from_ref(&shared_dir),
                &entry,
                &base_url,
                &base_url,
                &cancel,
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(
            main_zip_hits.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "pure remote meta-recipe should not download main.zip"
        );
        assert!(out.installed_count >= 5);
        assert!(user_dir.join("moran.schema.yaml").is_file());
        assert!(user_dir.join("lua/moran.lua").is_file());
        assert!(user_dir.join("zh-hans-t-essay-bgw.gram").is_file());

        // `moran_reverse` is auxiliary so only `moran` should be registered alongside existing `stroke`.
        let eff = load_effective_config(&user_dir, &[shared_dir]);
        assert!(eff.schema_list.contains(&"moran".to_string()));
        assert!(!eff.schema_list.contains(&"moran_reverse".to_string()));

        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = handle.join();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn local_folder_and_zip_import_overwrite_policy_and_updates_skip() {
        let tmp = std::env::temp_dir().join("rime_desktop_local_import_e2e_test");
        let _ = fs::remove_dir_all(&tmp);
        let user_dir = tmp.join("user");
        let src_dir = tmp.join("my_pack");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(src_dir.join("cn_dicts")).unwrap();

        fs::write(user_dir.join("custom_phrase.txt"), "OLD_USER_PHRASE").unwrap();
        fs::write(user_dir.join("user.yaml"), "var:\n  keep: true\n").unwrap();

        fs::write(
            src_dir.join("demo.schema.yaml"),
            "schema:\n  schema_id: demo\n",
        )
        .unwrap();
        fs::write(src_dir.join("cn_dicts/d.dict.yaml"), "name: d\n").unwrap();
        fs::write(src_dir.join("custom_phrase.txt"), "NEW_PACK_PHRASE").unwrap();
        fs::write(src_dir.join("user.yaml"), "var:\n  evil: true\n").unwrap();

        let mgr = PackageManager::new(NetworkSettings::default()).unwrap();
        let cancel = CancelToken::new();

        // Default: preserve existing custom_phrase.txt
        let req1 = LocalImportRequest {
            source_path: src_dir.clone(),
            is_zip: false,
            recipe_id: None,
            args: vec![],
            ignore_recipe_plain_import: false,
            overwrite_user_data: false,
        };
        let out1 = mgr
            .install_local_import(&user_dir, &[], &req1, &cancel, &mut |_| {})
            .unwrap();
        assert_eq!(out1.preserved_files, vec!["custom_phrase.txt"]);
        assert_eq!(
            fs::read_to_string(user_dir.join("custom_phrase.txt")).unwrap(),
            "OLD_USER_PHRASE"
        );
        assert!(
            fs::read_to_string(user_dir.join("user.yaml"))
                .unwrap()
                .contains("keep: true")
        );

        // With overwrite_user_data = true: backs up & overwrites custom_phrase.txt (never user.yaml)
        let req2 = LocalImportRequest {
            overwrite_user_data: true,
            ..req1
        };
        let out2 = mgr
            .install_local_import(&user_dir, &[], &req2, &cancel, &mut |_| {})
            .unwrap();
        assert!(
            out2.backed_up_files
                .contains(&"custom_phrase.txt".to_string())
        );
        assert_eq!(
            fs::read_to_string(user_dir.join("custom_phrase.txt")).unwrap(),
            "NEW_PACK_PHRASE"
        );
        assert!(
            fs::read_to_string(user_dir.join("user.yaml"))
                .unwrap()
                .contains("keep: true")
        );

        // Remote update check must skip local packages cleanly
        let updates = mgr.check_updates(&user_dir, &cancel).unwrap();
        assert!(updates.is_empty());

        // Uninstall local package removes schema/dict while preserving modified user data
        let pkg_id =
            crate::core::packages::local_import::package_id_for_local_path(&src_dir, false);
        let uninst = PackageManager::uninstall_package(&user_dir, &[], &pkg_id).unwrap();
        assert!(uninst.removed_count >= 2);
        assert!(!user_dir.join("demo.schema.yaml").exists());

        // Local Plum 2.0 recipe with relative `./sub` dependency and `[[steps]]`
        let plum_dir = tmp.join("local_plum2");
        fs::create_dir_all(plum_dir.join("sub")).unwrap();
        fs::write(
            plum_dir.join("sub/recipe.toml"),
            "[recipe]\nid = 'sub'\n[install]\nsource = ['*.yaml']\n",
        )
        .unwrap();
        fs::write(
            plum_dir.join("sub/sub_demo.schema.yaml"),
            "schema:\n  schema_id: sub_demo\n",
        )
        .unwrap();
        fs::write(
            plum_dir.join("recipe.toml"),
            r#"
[recipe]
id = "root"
dependencies = ["./sub"]
[install]
source = ["main_demo.schema.yaml"]
[[steps]]
add = ["main_demo"]
[[steps]]
patch = { config = "main_demo", key = "__include", value = "grammar:/hans" }
[[steps]]
select = "main_demo"
"#,
        )
        .unwrap();
        fs::write(
            plum_dir.join("main_demo.schema.yaml"),
            "schema:\n  schema_id: main_demo\n",
        )
        .unwrap();

        let req3 = LocalImportRequest {
            source_path: plum_dir,
            is_zip: false,
            recipe_id: None,
            args: vec![],
            ignore_recipe_plain_import: false,
            overwrite_user_data: false,
        };
        mgr.install_local_import(&user_dir, &[], &req3, &cancel, &mut |_| {})
            .unwrap();
        assert!(user_dir.join("sub_demo.schema.yaml").is_file());
        assert!(user_dir.join("main_demo.schema.yaml").is_file());
        let main_custom = fs::read_to_string(user_dir.join("main_demo.custom.yaml")).unwrap();
        assert!(main_custom.contains("__patch:"));
        assert!(main_custom.contains("grammar:/hans"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
