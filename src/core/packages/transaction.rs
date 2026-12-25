use crate::core::packages::manifest::{
    InstalledFileRecord, InstalledPackage, PackageManifest, is_user_data_file, normalize_rel_path,
    save_manifest, sha256_file,
};
use crate::core::packages::parser::PatchFileSpec;
use crate::core::patch::apply_recipe_patch_yaml;
use crate::core::yaml_io::{sanitize_id_for_dir, write_atomic};
use chrono::Local;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct PackageMeta {
    pub id: String,
    pub name: String,
    pub recipe: String,
    pub source_spec: String,
    pub version: String,
}

#[derive(Debug, Clone, Default)]
pub struct InstallOutcome {
    pub installed_count: usize,
    pub updated_count: usize,
    pub preserved_files: Vec<String>,
    pub backed_up_files: Vec<String>,
    pub removed_orphans: Vec<String>,
    pub patched_files: Vec<String>,
    pub version: String,
}

#[derive(Debug, Clone, Default)]
pub struct UninstallOutcome {
    pub removed_count: usize,
    pub preserved_files: Vec<String>,
}

enum RollbackAction {
    DeleteCreated(PathBuf),
    RestoreFromBackup { target: PathBuf, backup: PathBuf },
}

fn copy_to_backup(src: &Path, backup_root: &Path, rel_path: &str) -> Result<PathBuf, String> {
    let dst = backup_root.join(rel_path);
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建备份目录 {} 失败：{e}", parent.display()))?;
    }
    fs::copy(src, &dst).map_err(|e| format!("备份文件 {rel_path} 失败：{e}"))?;
    Ok(dst)
}

/// Copies `src` to `dst` in a single streaming pass while computing the lowercase hex SHA-256.
fn copy_and_sha256(src: &Path, dst: &Path) -> Result<String, String> {
    let mut reader =
        File::open(src).map_err(|e| format!("打开源文件 {} 失败：{e}", src.display()))?;
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建目标目录 {} 失败：{e}", parent.display()))?;
    }
    let mut writer =
        File::create(dst).map_err(|e| format!("写入目标文件 {} 失败：{e}", dst.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("读取文件 {} 失败：{e}", src.display()))?;
        if n == 0 {
            break;
        }
        writer
            .write_all(&buf[..n])
            .map_err(|e| format!("写入文件 {} 失败：{e}", dst.display()))?;
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn rollback_all(user_dir: &Path, actions: Vec<RollbackAction>) {
    for action in actions.into_iter().rev() {
        match action {
            RollbackAction::DeleteCreated(path) => {
                let _ = fs::remove_file(&path);
                cleanup_empty_parents(user_dir, path.parent());
            }
            RollbackAction::RestoreFromBackup { target, backup } => {
                if let Some(parent) = target.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::copy(&backup, &target);
            }
        }
    }
}

fn cleanup_empty_parents(user_dir: &Path, start_dir: Option<&Path>) {
    let mut cur = start_dir;
    while let Some(dir) = cur {
        if dir == user_dir || !dir.starts_with(user_dir) {
            break;
        }
        let is_empty = fs::read_dir(dir)
            .map(|mut it| it.next().is_none())
            .unwrap_or(false);
        if is_empty {
            if fs::remove_dir(dir).is_err() {
                break;
            }
            cur = dir.parent();
        } else {
            break;
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InstallOptions {
    /// When `true`, allow overwriting user-data files such as `*.custom.yaml` and
    /// `custom_phrase*.txt` (always backing them up first). `user.yaml` and
    /// `installation.yaml` remain protected regardless of this flag.
    pub overwrite_user_data: bool,
}

fn is_protected_runtime_file(rel_path: &str) -> bool {
    let fname = Path::new(rel_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(rel_path);
    fname == "user.yaml" || fname == "installation.yaml"
}

/// Executes an atomic install/upgrade transaction against `user_dir`, enforcing:
/// 1. User-modified files (and personal files like `custom_phrase.txt` / `*.custom.yaml`) are backed up & protected.
/// 2. Orphan files removed in newer versions are cleaned only if unmodified on disk and unowned by other packages.
/// 3. `patch_files` are merged non-destructively via `apply_recipe_patch_yaml`.
/// 4. Any error triggers full rollback of modified/created files.
#[cfg(test)]
pub fn execute_install_transaction(
    user_dir: &Path,
    rollback_dir: &Path,
    staging_files: &[(PathBuf, String)],
    patch_specs: &[PatchFileSpec],
    meta: &PackageMeta,
    manifest: &mut PackageManifest,
) -> Result<InstallOutcome, String> {
    execute_install_transaction_with_options(
        user_dir,
        rollback_dir,
        staging_files,
        patch_specs,
        meta,
        manifest,
        InstallOptions::default(),
    )
}

pub fn execute_install_transaction_with_options(
    user_dir: &Path,
    rollback_dir: &Path,
    staging_files: &[(PathBuf, String)],
    patch_specs: &[PatchFileSpec],
    meta: &PackageMeta,
    manifest: &mut PackageManifest,
    options: InstallOptions,
) -> Result<InstallOutcome, String> {
    fs::create_dir_all(user_dir)
        .map_err(|e| format!("无法创建 Rime 配置目录 {}：{e}", user_dir.display()))?;
    fs::create_dir_all(rollback_dir)
        .map_err(|e| format!("无法创建事务回滚目录 {}：{e}", rollback_dir.display()))?;

    let ts = Local::now().format("%Y%m%d-%H%M%S");
    let user_backup_dir = user_dir
        .join(".rime-desktop-backups")
        .join(format!("pkg-{}-{ts}", sanitize_id_for_dir(&meta.id)));

    let old_pkg = manifest.packages.iter().find(|p| p.id == meta.id).cloned();
    let old_files_map: HashMap<String, InstalledFileRecord> = old_pkg
        .as_ref()
        .map(|p| {
            p.files
                .iter()
                .map(|f| (f.path.clone(), f.clone()))
                .collect()
        })
        .unwrap_or_default();

    let other_owned: HashSet<String> = manifest
        .packages
        .iter()
        .filter(|p| p.id != meta.id)
        .flat_map(|p| p.files.iter().map(|f| f.path.clone()))
        .collect();

    let mut actions: Vec<RollbackAction> = Vec::new();
    let mut outcome = InstallOutcome {
        version: meta.version.clone(),
        ..Default::default()
    };
    let mut new_records: Vec<InstalledFileRecord> = Vec::with_capacity(staging_files.len());
    let mut new_paths: HashSet<String> = HashSet::with_capacity(staging_files.len());

    let mut next_manifest = manifest.clone();
    let res: Result<(), String> = (|| {
        for (src_path, raw_rel) in staging_files {
            let rel_path = normalize_rel_path(raw_rel)?;
            new_paths.insert(rel_path.clone());
            let target = user_dir.join(&rel_path);
            let is_user_data = is_user_data_file(&rel_path);
            let must_preserve = is_protected_runtime_file(&rel_path)
                || (is_user_data && !options.overwrite_user_data);

            if target.exists() {
                if !target.is_file() {
                    return Err(format!("目标路径不是常规文件：{}", target.display()));
                }
                let old_rec = old_files_map.get(&rel_path);
                let lengths_differ = match (fs::metadata(&target), fs::metadata(src_path)) {
                    (Ok(tm), Ok(sm)) => tm.len() != sm.len(),
                    _ => false,
                };

                // Fast path when no previous manifest record exists and file lengths already differ:
                // avoids unnecessary SHA-256 reads on large untouched/user files.
                if old_rec.is_none() && lengths_differ {
                    if must_preserve {
                        copy_to_backup(&target, &user_backup_dir, &rel_path)?;
                        outcome.preserved_files.push(rel_path.clone());
                        new_records.push(InstalledFileRecord {
                            path: rel_path,
                            sha256: String::new(),
                            preserve_if_modified: true,
                        });
                    } else {
                        copy_to_backup(&target, &user_backup_dir, &rel_path)?;
                        let rb = copy_to_backup(&target, rollback_dir, &rel_path)?;
                        actions.push(RollbackAction::RestoreFromBackup {
                            target: target.clone(),
                            backup: rb,
                        });
                        let new_sha = copy_and_sha256(src_path, &target)?;
                        outcome.backed_up_files.push(rel_path.clone());
                        outcome.updated_count += 1;
                        new_records.push(InstalledFileRecord {
                            path: rel_path,
                            sha256: new_sha,
                            preserve_if_modified: is_user_data,
                        });
                    }
                    continue;
                }

                let new_sha = sha256_file(src_path)?;
                let disk_sha = sha256_file(&target)?;
                if disk_sha == new_sha {
                    let preserve_flag = old_rec
                        .map(|r| r.preserve_if_modified)
                        .unwrap_or(is_user_data);
                    let recorded_sha = old_rec.map(|r| r.sha256.clone()).unwrap_or(new_sha);
                    new_records.push(InstalledFileRecord {
                        path: rel_path,
                        sha256: recorded_sha,
                        preserve_if_modified: preserve_flag,
                    });
                    continue;
                }

                let matches_old_manifest = old_rec
                    .map(|r| !r.sha256.is_empty() && r.sha256 == disk_sha)
                    .unwrap_or(false);

                if is_protected_runtime_file(&rel_path) {
                    copy_to_backup(&target, &user_backup_dir, &rel_path)?;
                    outcome.preserved_files.push(rel_path.clone());
                    let preserved_sha = old_rec.map(|r| r.sha256.clone()).unwrap_or_default();
                    new_records.push(InstalledFileRecord {
                        path: rel_path,
                        sha256: preserved_sha,
                        preserve_if_modified: true,
                    });
                } else if matches_old_manifest {
                    let rb = copy_to_backup(&target, rollback_dir, &rel_path)?;
                    actions.push(RollbackAction::RestoreFromBackup {
                        target: target.clone(),
                        backup: rb,
                    });
                    fs::copy(src_path, &target)
                        .map_err(|e| format!("更新文件 {rel_path} 失败：{e}"))?;
                    outcome.updated_count += 1;
                    new_records.push(InstalledFileRecord {
                        path: rel_path,
                        sha256: new_sha,
                        preserve_if_modified: is_user_data,
                    });
                } else if must_preserve {
                    copy_to_backup(&target, &user_backup_dir, &rel_path)?;
                    outcome.preserved_files.push(rel_path.clone());
                    let preserved_sha = old_rec.map(|r| r.sha256.clone()).unwrap_or_default();
                    new_records.push(InstalledFileRecord {
                        path: rel_path,
                        sha256: preserved_sha,
                        preserve_if_modified: true,
                    });
                } else {
                    copy_to_backup(&target, &user_backup_dir, &rel_path)?;
                    let rb = copy_to_backup(&target, rollback_dir, &rel_path)?;
                    actions.push(RollbackAction::RestoreFromBackup {
                        target: target.clone(),
                        backup: rb,
                    });
                    fs::copy(src_path, &target)
                        .map_err(|e| format!("覆盖文件 {rel_path} 失败：{e}"))?;
                    outcome.backed_up_files.push(rel_path.clone());
                    outcome.updated_count += 1;
                    new_records.push(InstalledFileRecord {
                        path: rel_path,
                        sha256: new_sha,
                        preserve_if_modified: is_user_data,
                    });
                }
            } else {
                let new_sha = copy_and_sha256(src_path, &target)?;
                actions.push(RollbackAction::DeleteCreated(target));
                outcome.installed_count += 1;
                new_records.push(InstalledFileRecord {
                    path: rel_path,
                    sha256: new_sha,
                    preserve_if_modified: is_user_data,
                });
            }
        }

        // Cleanup orphan files from previous version if unmodified and unshared.
        if let Some(prev) = &old_pkg {
            for old_rec in &prev.files {
                if new_paths.contains(&old_rec.path) || other_owned.contains(&old_rec.path) {
                    continue;
                }
                if old_rec.sha256.is_empty() {
                    continue;
                }
                let target = user_dir.join(&old_rec.path);
                if target.is_file() {
                    let disk_sha = sha256_file(&target)?;
                    if disk_sha == old_rec.sha256 {
                        let rb = copy_to_backup(&target, rollback_dir, &old_rec.path)?;
                        actions.push(RollbackAction::RestoreFromBackup {
                            target: target.clone(),
                            backup: rb,
                        });
                        fs::remove_file(&target)
                            .map_err(|e| format!("清理旧版本文件 {} 失败：{e}", old_rec.path))?;
                        cleanup_empty_parents(user_dir, target.parent());
                        outcome.removed_orphans.push(old_rec.path.clone());
                    }
                }
            }
        }

        // Apply non-destructive recipe patch_files.
        let mut patched_list = Vec::new();
        for pspec in patch_specs {
            let rel_target = normalize_rel_path(&pspec.target_file)?;
            let target = user_dir.join(&rel_target);
            let existing_raw = if target.is_file() {
                copy_to_backup(&target, &user_backup_dir, &rel_target)?;
                let rb = copy_to_backup(&target, rollback_dir, &rel_target)?;
                actions.push(RollbackAction::RestoreFromBackup {
                    target: target.clone(),
                    backup: rb,
                });
                Some(
                    fs::read_to_string(&target)
                        .map_err(|e| format!("读取补丁目标 {rel_target} 失败：{e}"))?,
                )
            } else {
                actions.push(RollbackAction::DeleteCreated(target.clone()));
                None
            };

            let rendered = apply_recipe_patch_yaml(existing_raw.as_deref(), &pspec.ops);
            write_atomic(&target, &rendered)?;
            patched_list.push(rel_target);
        }
        outcome.patched_files = patched_list.clone();

        // Update manifest entry only after persistence succeeds.
        next_manifest.packages.retain(|p| p.id != meta.id);
        next_manifest.packages.push(InstalledPackage {
            id: meta.id.clone(),
            name: meta.name.clone(),
            recipe: meta.recipe.clone(),
            source_spec: meta.source_spec.clone(),
            version: meta.version.clone(),
            installed_at: Local::now().to_rfc3339(),
            files: new_records,
            patched_files: patched_list,
        });
        save_manifest(user_dir, &next_manifest)?;
        Ok(())
    })();

    if let Err(err) = res {
        rollback_all(user_dir, actions);
        return Err(err);
    }

    *manifest = next_manifest;
    Ok(outcome)
}

/// Cleanly uninstalls a package by removing only exclusively owned, unmodified files
/// and backing up/preserving user-modified files.
pub fn execute_uninstall_transaction(
    user_dir: &Path,
    pkg_id: &str,
    manifest: &mut PackageManifest,
) -> Result<UninstallOutcome, String> {
    let Some(pos) = manifest.packages.iter().position(|p| p.id == pkg_id) else {
        return Err(format!("未找到已安装包 `{pkg_id}`"));
    };
    let pkg = manifest.packages[pos].clone();

    let other_owned: HashSet<String> = manifest
        .packages
        .iter()
        .filter(|p| p.id != pkg_id)
        .flat_map(|p| p.files.iter().map(|f| f.path.clone()))
        .collect();

    let ts = Local::now().format("%Y%m%d-%H%M%S");
    let user_backup_dir = user_dir
        .join(".rime-desktop-backups")
        .join(format!("uninstall-{}-{ts}", sanitize_id_for_dir(pkg_id)));

    let mut outcome = UninstallOutcome::default();

    for rec in &pkg.files {
        if other_owned.contains(&rec.path) {
            continue;
        }
        let Ok(rel) = normalize_rel_path(&rec.path) else {
            continue;
        };
        let target = user_dir.join(&rel);
        if !target.is_file() {
            continue;
        }
        let disk_sha = sha256_file(&target)?;
        if !rec.sha256.is_empty() && disk_sha == rec.sha256 {
            fs::remove_file(&target).map_err(|e| format!("删除文件 {} 失败：{e}", rec.path))?;
            cleanup_empty_parents(user_dir, target.parent());
            outcome.removed_count += 1;
        } else {
            let _ = copy_to_backup(&target, &user_backup_dir, &rel);
            outcome.preserved_files.push(rel);
        }
    }

    manifest.packages.remove(pos);
    save_manifest(user_dir, manifest)?;
    Ok(outcome)
}
