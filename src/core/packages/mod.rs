pub mod fetcher;
pub mod manifest;
pub mod parser;
pub mod registry;
pub mod transaction;

use crate::core::config::load_effective_config;
use crate::core::packages::fetcher::{
    ArchiveFetcher, CancelToken, PackageError, ProgressPhase, ProgressUpdate,
};
use crate::core::packages::manifest::{load_manifest, normalize_rel_path};
use crate::core::packages::parser::{
    PatchFileSpec, fallback_scan_rime_files, find_recipe_file, parse_recipe_yaml,
    resolve_install_files,
};
use crate::core::packages::registry::{
    CatalogEntry, PackageSource, builtin_catalog, is_installed_in_dirs, source_from_spec,
};
use crate::core::packages::transaction::{
    InstallOutcome, PackageMeta, UninstallOutcome, execute_install_transaction,
    execute_uninstall_transaction,
};
use crate::core::patch::{save_previously_selected_schema, save_sanitized_schema_list};
use crate::core::schema::{is_auxiliary_schema, scan_schemas, schema_file_exists};
use crate::core::types::NetworkSettings;
use crate::core::yaml_io::{cache_root_dir, sanitize_id_for_dir};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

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

pub struct PackageManager {
    fetcher: ArchiveFetcher,
}

impl PackageManager {
    pub fn new(network: NetworkSettings) -> Result<Self, String> {
        Ok(Self {
            fetcher: ArchiveFetcher::new(network)?,
        })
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

        let (staging_files, patch_specs): (Vec<(PathBuf, String)>, Vec<PatchFileSpec>) =
            match &entry.source {
                PackageSource::GitHubRecipe {
                    repo,
                    branch,
                    recipe_path,
                    args,
                } => {
                    let archive_path = guard.dir.join("archive.zip");
                    let mut dl_res = self.fetcher.download_file_streaming(
                        &remote.download_url,
                        &archive_path,
                        cancel,
                        &mut |dl, total| {
                            on_progress(ProgressUpdate {
                                phase: ProgressPhase::Downloading,
                                message: format!("正在下载 {}...", entry.name),
                                downloaded_bytes: dl,
                                total_bytes: total,
                            });
                        },
                    );

                    // Fallback to `master` if branch wasn't specified and `main` 404'd.
                    if dl_res.is_err() && branch.is_none() && !cancel.is_cancelled() {
                        let master_url = format!(
                            "{}/{repo}/archive/refs/heads/master.zip",
                            web_base.trim_end_matches('/')
                        );
                        if master_url != remote.download_url {
                            dl_res = self.fetcher.download_file_streaming(
                                &master_url,
                                &archive_path,
                                cancel,
                                &mut |dl, total| {
                                    on_progress(ProgressUpdate {
                                        phase: ProgressPhase::Downloading,
                                        message: format!("正在下载 {} (master)...", entry.name),
                                        downloaded_bytes: dl,
                                        total_bytes: total,
                                    });
                                },
                            );
                        }
                    }
                    dl_res?;

                    on_progress(ProgressUpdate {
                        phase: ProgressPhase::Extracting,
                        message: format!("正在解压 {}...", entry.name),
                        downloaded_bytes: 0,
                        total_bytes: None,
                    });
                    ArchiveFetcher::extract_zip_to_staging(
                        &archive_path,
                        &extracted_dir,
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

                    if let Some(recipe_file) =
                        find_recipe_file(&extracted_dir, recipe_path.as_deref())
                    {
                        let raw_recipe = fs::read_to_string(&recipe_file)
                            .map_err(|e| PackageError::Message(format!("读取配方文件失败：{e}")))?;
                        let parsed =
                            parse_recipe_yaml(&raw_recipe, args).map_err(PackageError::Message)?;

                        for dl_spec in &parsed.download_files {
                            let dest = extracted_dir.join(&dl_spec.local_path);
                            self.fetcher.download_file_streaming(
                                &dl_spec.url,
                                &dest,
                                cancel,
                                &mut |dl, total| {
                                    on_progress(ProgressUpdate {
                                        phase: ProgressPhase::Downloading,
                                        message: format!(
                                            "正在下载附加资源 {}...",
                                            dl_spec.local_path
                                        ),
                                        downloaded_bytes: dl,
                                        total_bytes: total,
                                    });
                                },
                            )?;
                        }

                        let files = if parsed.install_files.is_empty() {
                            if parsed.patch_files.is_empty() {
                                fallback_scan_rime_files(&extracted_dir)
                                    .map_err(PackageError::Message)?
                            } else {
                                Vec::new()
                            }
                        } else {
                            resolve_install_files(&extracted_dir, &parsed.install_files)
                                .map_err(PackageError::Message)?
                        };
                        (files, parsed.patch_files)
                    } else if recipe_path.is_some() {
                        return Err(PackageError::Message(format!(
                            "仓库 `{repo}` 中未找到指定配方 `{}`",
                            recipe_path.as_deref().unwrap_or("")
                        )));
                    } else {
                        let files = fallback_scan_rime_files(&extracted_dir)
                            .map_err(PackageError::Message)?;
                        (files, Vec::new())
                    }
                }
                PackageSource::GitHubReleaseAsset {
                    asset_pattern,
                    install_path,
                    ..
                } => {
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
                        let files = fallback_scan_rime_files(&extracted_dir)
                            .map_err(PackageError::Message)?;
                        (files, Vec::new())
                    } else {
                        let clean_rel =
                            normalize_rel_path(&asset_filename).map_err(PackageError::Message)?;
                        (vec![(download_target, clean_rel)], Vec::new())
                    }
                }
            };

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
            version: remote.version,
        };

        let installed_rel_paths: Vec<String> =
            staging_files.iter().map(|(_, rel)| rel.clone()).collect();
        let has_custom_default_patch = patch_specs
            .iter()
            .any(|p| p.target_file == "default.custom.yaml");

        let outcome = execute_install_transaction(
            user_dir,
            &rollback_dir,
            &staging_files,
            &patch_specs,
            &meta,
            &mut manifest,
        )
        .map_err(PackageError::Message)?;

        sync_schema_list_after_install(
            user_dir,
            shared_dirs,
            &installed_rel_paths,
            has_custom_default_patch,
        )
        .map_err(PackageError::Message)?;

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

        // Deduplicate remote queries by version-determining identity (e.g. multiple recipes
        // in the same GitHub repo + branch share one commit query).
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

/// Ensures `default.custom.yaml`'s `schema_list` contains only schemas that actually exist
/// on disk (filtering out missing upstream `default.yaml` entries like Debian `rime-prelude`'s
/// `bopomofo`/`cangjie5`), and registers newly installed primary schemas when no recipe patch
/// explicitly wrote `default.custom.yaml`.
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

/// Removes deleted schemas from `default.custom.yaml`'s `schema_list` and updates
/// `user.yaml`'s `previously_selected_schema` if it pointed to an uninstalled schema.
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

        let res =
            execute_install_transaction(&user_dir, &rollback, &files, &[], &meta, &mut manifest);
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
}
