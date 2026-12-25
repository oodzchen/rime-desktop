use crate::core::packages::catalog::{InspectSubRecipe, PlumCatalog};
use crate::core::packages::fetcher::{ArchiveFetcher, CancelToken};
use crate::core::packages::manifest::{is_user_data_file, normalize_rel_path};
use crate::core::packages::parser::{find_recipe_file, parse_recipe_yaml, resolve_install_files};
use crate::core::packages::plum2::{
    is_dev_aggregator_recipe, parse_recipe_toml, resolve_plum2_install_files,
};
use crate::core::yaml_io::{cache_root_dir, sanitize_id_for_dir};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalImportKind {
    Plum2Recipe,
    Plum1Recipe,
    PlainConfigPack,
}

impl LocalImportKind {
    pub fn label_zh(self) -> &'static str {
        match self {
            LocalImportKind::Plum2Recipe => "Plum 2.0 配方包",
            LocalImportKind::Plum1Recipe => "Plum v1 配方包",
            LocalImportKind::PlainConfigPack => "普通 Rime 配置包",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LocalImportPreview {
    pub source_path: PathBuf,
    pub is_zip: bool,
    pub kind: LocalImportKind,
    pub sub_recipes: Vec<InspectSubRecipe>,
    pub selected_recipe_index: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    pub matched_file_count: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    pub detected_schemas: Vec<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub user_data_files: Vec<String>,
    pub summary: String,
}

impl LocalImportPreview {
    pub fn has_recipe(&self) -> bool {
        matches!(
            self.kind,
            LocalImportKind::Plum2Recipe | LocalImportKind::Plum1Recipe
        )
    }
}

#[derive(Debug, Clone)]
pub struct LocalImportRequest {
    pub source_path: PathBuf,
    pub is_zip: bool,
    pub recipe_id: Option<String>,
    pub args: Vec<(String, String)>,
    pub ignore_recipe_plain_import: bool,
    pub overwrite_user_data: bool,
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Result<Self, String> {
        let dir = cache_root_dir()
            .join("staging")
            .join(format!("{prefix}-{}", std::process::id()));
        if dir.exists() {
            let _ = fs::remove_dir_all(&dir);
        }
        fs::create_dir_all(&dir)
            .map_err(|e| format!("创建临时解压目录 {} 失败：{e}", dir.display()))?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn display_name_for_local_path(path: &Path, is_zip: bool) -> String {
    let raw = if is_zip {
        path.file_stem()
    } else {
        path.file_name()
    }
    .and_then(|s| s.to_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .unwrap_or("local-config");
    raw.to_string()
}

pub fn package_id_for_local_path(path: &Path, is_zip: bool) -> String {
    let stem = display_name_for_local_path(path, is_zip);
    let safe = sanitize_id_for_dir(&stem);
    format!("local:{safe}")
}

/// Validates that `source_path` exists and, if it is a folder, does not overlap with `user_dir`.
pub fn validate_local_import_source(source_path: &Path, user_dir: &Path) -> Result<bool, String> {
    if !source_path.exists() {
        return Err(format!("所选路径不存在：{}", source_path.display()));
    }
    if source_path.is_dir() {
        let canon_src = source_path
            .canonicalize()
            .map_err(|e| format!("无法访问目录 {}：{e}", source_path.display()))?;
        if user_dir.exists()
            && let Ok(canon_user) = user_dir.canonicalize()
            && (canon_src == canon_user
                || canon_src.starts_with(&canon_user)
                || canon_user.starts_with(&canon_src))
        {
            return Err("不能导入当前正在使用的 Rime 配置目录本身或其父/子目录。".to_string());
        }
        return Ok(false);
    }
    if source_path.is_file() {
        let is_zip = source_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        if !is_zip {
            return Err("仅支持导入文件夹或 .zip 压缩包。".to_string());
        }
        return Ok(true);
    }
    Err("所选路径既不是文件夹也不是 ZIP 压缩包。".to_string())
}

fn is_excluded_plain_dir(dir_name: &str) -> bool {
    let lower = dir_name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        ".git"
            | ".github"
            | ".vscode"
            | ".idea"
            | ".rime-desktop-backups"
            | "build"
            | "sync"
            | "tools"
            | "tests"
            | "docs"
            | "__macosx"
    ) || lower.ends_with(".userdb")
}

fn is_excluded_plain_file(fname: &str) -> bool {
    let lower = fname.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        ".ds_store"
            | "thumbs.db"
            | ".gitignore"
            | ".gitattributes"
            | ".nojekyll"
            | ".rime-desktop-packages.yaml"
            | "installation.yaml"
            | "user.yaml"
            | "makefile"
            | "cmakelists.txt"
            | "recipe.yaml"
            | "recipe.toml"
            | "catalog.toml"
            | "pyproject.toml"
            | "uv.lock"
            | "cargo.toml"
            | "cargo.lock"
    ) || lower.ends_with(".recipe.yaml")
        || lower.ends_with(".recipe.toml")
        || lower.ends_with(".ldb")
        || lower.ends_with(".log")
        || lower.ends_with(".bin")
        || lower.ends_with(".py")
        || lower.ends_with(".sh")
        || lower.ends_with(".bat")
        || lower.ends_with(".ps1")
        || lower.ends_with(".md")
        || lower.starts_with("license")
        || lower.starts_with("copying")
        || lower.starts_with("readme")
}

fn is_allowed_plain_file(fname: &str, in_subdir: bool) -> bool {
    let lower = fname.to_ascii_lowercase();
    if is_excluded_plain_file(&lower) {
        return false;
    }
    let common = lower.ends_with(".yaml")
        || lower.ends_with(".txt")
        || lower.ends_with(".gram")
        || lower.ends_with(".lua")
        || lower.ends_with(".json")
        || lower.ends_with(".ocd")
        || lower.ends_with(".ocd2");
    if in_subdir {
        common
            || lower.ends_with(".dict")
            || lower.ends_with(".css")
            || lower.ends_with(".png")
            || lower.ends_with(".svg")
    } else {
        common
    }
}

fn walk_plain_dir(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut BTreeMap<String, PathBuf>,
) -> Result<(), String> {
    if depth > 8 {
        return Ok(());
    }
    let entries =
        fs::read_dir(dir).map_err(|e| format!("读取本地目录 {} 失败：{e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let fname = entry.file_name();
        let fname_str = fname.to_string_lossy();
        if meta.is_dir() {
            if is_excluded_plain_dir(&fname_str) {
                continue;
            }
            walk_plain_dir(root, &path, depth + 1, out)?;
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        if !is_allowed_plain_file(&fname_str, depth > 0) {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let Ok(rel_norm) = normalize_rel_path(&rel.to_string_lossy()) else {
            continue;
        };
        out.insert(rel_norm, path);
    }
    Ok(())
}

/// Scans a plain local Rime configuration folder (or extracted ZIP) for importable files,
/// excluding git/IDE metadata, runtime userdb/installation state, build artifacts, and scripts.
pub fn scan_local_plain_rime_files(root: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    let canonical_root = root
        .canonicalize()
        .map_err(|e| format!("无法访问目录 {}：{e}", root.display()))?;
    let mut out: BTreeMap<String, PathBuf> = BTreeMap::new();
    walk_plain_dir(&canonical_root, &canonical_root, 0, &mut out)?;
    Ok(out.into_iter().map(|(dest, src)| (src, dest)).collect())
}

fn summarize_files(files: &[(PathBuf, String)]) -> (Vec<String>, Vec<String>) {
    let mut schemas = Vec::new();
    let mut user_data = Vec::new();
    for (_, rel) in files {
        if !rel.contains('/') && rel.ends_with(".schema.yaml") {
            let id = rel.trim_end_matches(".schema.yaml").to_string();
            if !id.is_empty() && !schemas.contains(&id) {
                schemas.push(id);
            }
        }
        if is_user_data_file(rel) && !user_data.contains(rel) {
            user_data.push(rel.clone());
        }
    }
    (schemas, user_data)
}

/// Inspects a local directory or ZIP archive without modifying `user_dir`.
pub fn inspect_local_import(
    source_path: &Path,
    user_dir: &Path,
    ignore_recipe: bool,
) -> Result<LocalImportPreview, String> {
    let is_zip = validate_local_import_source(source_path, user_dir)?;

    let _guard;
    let scan_root: PathBuf = if is_zip {
        let guard = TempDirGuard::new("local-inspect")?;
        let cancel = CancelToken::new();
        ArchiveFetcher::extract_zip_to_staging_smart(
            source_path,
            guard.path(),
            true,
            true,
            &cancel,
            &mut |_, _| {},
        )
        .map_err(|e| e.to_string())?;
        let p = guard.path().to_path_buf();
        _guard = Some(guard);
        p
    } else {
        _guard = None;
        source_path.to_path_buf()
    };

    let has_recipe_toml = scan_root.join("recipe.toml").is_file();
    let has_catalog_toml = scan_root.join("catalog.toml").is_file();
    let v1_recipe = find_recipe_file(&scan_root, None);

    let kind = if has_recipe_toml || has_catalog_toml {
        LocalImportKind::Plum2Recipe
    } else if v1_recipe.is_some() {
        LocalImportKind::Plum1Recipe
    } else {
        LocalImportKind::PlainConfigPack
    };

    let mut sub_recipes = Vec::new();
    if has_catalog_toml
        && let Ok(cat) = PlumCatalog::load_from_file(&scan_root.join("catalog.toml"))
    {
        for def in cat.selectable_user_recipes() {
            sub_recipes.push(InspectSubRecipe::from_catalog_def(def, &[]));
        }
    }

    let selected_recipe_index = sub_recipes
        .iter()
        .position(|r| r.id == "standard")
        .or_else(|| sub_recipes.iter().position(|r| r.id == "full"))
        .unwrap_or(0);

    let mut warnings = Vec::new();
    let preview_files: Vec<(PathBuf, String)> = if ignore_recipe
        || kind == LocalImportKind::PlainConfigPack
    {
        scan_local_plain_rime_files(&scan_root)?
    } else if kind == LocalImportKind::Plum2Recipe {
        if has_recipe_toml {
            let raw = fs::read_to_string(scan_root.join("recipe.toml"))
                .map_err(|e| format!("读取 recipe.toml 失败：{e}"))?;
            let doc = parse_recipe_toml(&raw)?;
            if is_dev_aggregator_recipe(&doc) {
                warnings
                    .push("检测到源码/聚合仓库配方（需先构建或从子配方/外部源拉取）。".to_string());
                Vec::new()
            } else {
                if !doc.recipe.dependencies.is_empty() {
                    warnings.push(format!(
                        "该配方声明了 {} 项依赖，导入时将按需解析。",
                        doc.recipe.dependencies.len()
                    ));
                }
                resolve_plum2_install_files(&scan_root, doc.install.as_ref())?
            }
        } else {
            warnings.push("检测到 catalog.toml，请选择要导入的子配方。".to_string());
            Vec::new()
        }
    } else if let Some(ref rf) = v1_recipe {
        let raw = fs::read_to_string(rf).map_err(|e| format!("读取配方文件失败：{e}"))?;
        let parsed = parse_recipe_yaml(&raw, &[])?;
        if !parsed.download_files.is_empty() {
            warnings.push(format!(
                "该配方包含 {} 个需联网下载的附加资源。",
                parsed.download_files.len()
            ));
        }
        if parsed.install_files.is_empty() {
            scan_local_plain_rime_files(&scan_root)?
        } else {
            resolve_install_files(&scan_root, &parsed.install_files)?
        }
    } else {
        scan_local_plain_rime_files(&scan_root)?
    };

    let (detected_schemas, user_data_files) = summarize_files(&preview_files);
    let mut summary_parts = vec![format!("识别类型：{}", kind.label_zh())];
    if ignore_recipe && kind != LocalImportKind::PlainConfigPack {
        summary_parts.push("当前模式：忽略配方，直接扫描配置文件".to_string());
    }
    if !preview_files.is_empty() {
        summary_parts.push(format!("预计导入 {} 个文件", preview_files.len()));
    }
    if !detected_schemas.is_empty() {
        summary_parts.push(format!("发现方案：{}", detected_schemas.join("、")));
    }
    if !user_data_files.is_empty() {
        summary_parts.push(format!(
            "含 {} 个个人配置/短语文件（默认保留本地已有修改）",
            user_data_files.len()
        ));
    }
    summary_parts.extend(warnings);

    Ok(LocalImportPreview {
        source_path: source_path.to_path_buf(),
        is_zip,
        kind,
        sub_recipes,
        selected_recipe_index,
        matched_file_count: preview_files.len(),
        detected_schemas,
        user_data_files,
        summary: summary_parts.join(" · "),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    #[test]
    fn scans_plain_folder_filtering_metadata_and_userdb() {
        let tmp = std::env::temp_dir().join("rime_desktop_local_scan_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("cn_dicts")).unwrap();
        fs::create_dir_all(tmp.join("opencc")).unwrap();
        fs::create_dir_all(tmp.join("rime_ice.userdb")).unwrap();
        fs::create_dir_all(tmp.join(".git")).unwrap();
        fs::create_dir_all(tmp.join("build")).unwrap();

        fs::write(
            tmp.join("rime_ice.schema.yaml"),
            "schema:\n  schema_id: rime_ice\n",
        )
        .unwrap();
        fs::write(tmp.join("default.custom.yaml"), "patch: {}\n").unwrap();
        fs::write(tmp.join("custom_phrase.txt"), "hi").unwrap();
        fs::write(tmp.join("user.yaml"), "var: {}\n").unwrap();
        fs::write(tmp.join("installation.yaml"), "id: 1\n").unwrap();
        fs::write(tmp.join("README.md"), "doc").unwrap();
        fs::write(tmp.join("Makefile"), "all:").unwrap();
        fs::write(tmp.join("sync.py"), "x").unwrap();
        fs::write(tmp.join("cn_dicts/base.dict.yaml"), "dict").unwrap();
        fs::write(tmp.join("opencc/emoji.json"), "{}").unwrap();
        fs::write(tmp.join("rime_ice.userdb/0001.ldb"), "db").unwrap();
        fs::write(tmp.join(".git/HEAD"), "ref").unwrap();
        fs::write(tmp.join("build/cache.bin"), "bin").unwrap();

        let files = scan_local_plain_rime_files(&tmp).unwrap();
        let rels: Vec<&str> = files.iter().map(|(_, r)| r.as_str()).collect();
        assert_eq!(
            rels,
            vec![
                "cn_dicts/base.dict.yaml",
                "custom_phrase.txt",
                "default.custom.yaml",
                "opencc/emoji.json",
                "rime_ice.schema.yaml",
            ]
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rejects_self_dir_and_inspects_zip_and_plum2_folder() {
        let tmp = std::env::temp_dir().join("rime_desktop_local_inspect_test");
        let _ = fs::remove_dir_all(&tmp);
        let user_dir = tmp.join("user");
        let sub_inside = user_dir.join("sub");
        let pkg_dir = tmp.join("pkg");
        fs::create_dir_all(&sub_inside).unwrap();
        fs::create_dir_all(&pkg_dir).unwrap();

        assert!(validate_local_import_source(&user_dir, &user_dir).is_err());
        assert!(validate_local_import_source(&sub_inside, &user_dir).is_err());
        assert!(validate_local_import_source(&tmp, &user_dir).is_err());

        fs::write(
            pkg_dir.join("catalog.toml"),
            r#"
[recipes.standard]
name = "标准版"
description = "测试配方"
dependencies = ["octagram-{variant}"]

[recipes.standard.params]
variant = { default = "hans", values = ["hant", "hans"] }
"#,
        )
        .unwrap();
        fs::write(
            pkg_dir.join("recipe.toml"),
            "[recipe]\nid = 'demo'\n[install]\nexclude = ['**']\n",
        )
        .unwrap();

        let preview = inspect_local_import(&pkg_dir, &user_dir, false).unwrap();
        assert_eq!(preview.kind, LocalImportKind::Plum2Recipe);
        assert_eq!(preview.sub_recipes.len(), 1);
        assert_eq!(preview.sub_recipes[0].id, "standard");

        let zip_path = tmp.join("backup.zip");
        {
            let f = fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = SimpleFileOptions::default();
            zw.start_file("my-backup/demo.schema.yaml", opts).unwrap();
            zw.write_all(b"schema:\n  schema_id: demo\n").unwrap();
            zw.start_file("my-backup/default.custom.yaml", opts)
                .unwrap();
            zw.write_all(b"patch:\n  menu/page_size: 7\n").unwrap();
            zw.finish().unwrap();
        }
        let zip_preview = inspect_local_import(&zip_path, &user_dir, false).unwrap();
        assert!(zip_preview.is_zip);
        assert_eq!(zip_preview.kind, LocalImportKind::PlainConfigPack);
        assert_eq!(zip_preview.matched_file_count, 2);
        assert_eq!(zip_preview.detected_schemas, vec!["demo"]);
        assert_eq!(zip_preview.user_data_files, vec!["default.custom.yaml"]);

        let _ = fs::remove_dir_all(&tmp);
    }
}
