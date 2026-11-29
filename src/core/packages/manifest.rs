use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Component, Path};

pub const MANIFEST_FILENAME: &str = ".rime-desktop-packages.yaml";

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct PackageManifest {
    #[serde(default)]
    pub packages: Vec<InstalledPackage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledPackage {
    pub id: String,
    pub name: String,
    pub recipe: String,
    pub source_spec: String,
    pub version: String,
    pub installed_at: String,
    #[serde(default)]
    pub files: Vec<InstalledFileRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patched_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledFileRecord {
    pub path: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub preserve_if_modified: bool,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Loads `.rime-desktop-packages.yaml` from `user_dir`, returning an empty manifest if absent.
pub fn load_manifest(user_dir: &Path) -> Result<PackageManifest, String> {
    let path = user_dir.join(MANIFEST_FILENAME);
    if !path.is_file() {
        return Ok(PackageManifest::default());
    }
    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("读取包清单 {MANIFEST_FILENAME} 失败：{e}"))?;
    if raw.trim().is_empty() {
        return Ok(PackageManifest::default());
    }
    serde_yaml_ng::from_str::<PackageManifest>(&raw)
        .map_err(|e| format!("解析包清单 {MANIFEST_FILENAME} 失败：{e}"))
}

/// Atomically writes `.rime-desktop-packages.yaml` inside `user_dir`.
pub fn save_manifest(user_dir: &Path, manifest: &PackageManifest) -> Result<(), String> {
    fs::create_dir_all(user_dir)
        .map_err(|e| format!("创建 Rime 配置目录 {} 失败：{e}", user_dir.display()))?;
    let body = serde_yaml_ng::to_string(manifest)
        .map_err(|e| format!("序列化包清单失败：{e}"))?;
    let content = format!("# Managed by Rime Desktop\n{body}");
    let target = user_dir.join(MANIFEST_FILENAME);
    let tmp = user_dir.join(format!(".{MANIFEST_FILENAME}.tmp"));
    fs::write(&tmp, content).map_err(|e| format!("写入包清单临时文件失败：{e}"))?;
    fs::rename(&tmp, &target).map_err(|e| format!("保存 {MANIFEST_FILENAME} 失败：{e}"))?;
    Ok(())
}

/// Computes lowercase hex SHA-256 digest of a file using streaming reads.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let file = File::open(path)
        .map_err(|e| format!("打开文件 {} 计算校验和失败：{e}", path.display()))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("读取文件 {} 失败：{e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Identifies files containing user personal customizations or runtime state that
/// should be preserved when modified locally.
pub fn is_user_data_file(rel_path: &str) -> bool {
    let fname = Path::new(rel_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(rel_path);
    fname == "custom_phrase.txt"
        || (fname.starts_with("custom_phrase") && fname.ends_with(".txt"))
        || fname.ends_with(".custom.yaml")
        || fname == "user.yaml"
        || fname == "installation.yaml"
}

/// Normalizes a relative path with `/` separators and rejects empty, absolute, or `..` traversal paths.
pub fn normalize_rel_path(raw: &str) -> Result<String, String> {
    let replaced = raw.trim().replace('\\', "/");
    if replaced.is_empty() {
        return Err("文件路径不能为空".to_string());
    }
    if replaced.starts_with('/') {
        return Err(format!("不允许使用绝对路径：{raw}"));
    }
    let mut parts = Vec::new();
    for comp in Path::new(&replaced).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg
                    .to_str()
                    .ok_or_else(|| format!("文件路径包含非法字符：{raw}"))?;
                if !s.is_empty() {
                    parts.push(s.to_string());
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("不允许的路径穿越或根路径：{raw}"));
            }
        }
    }
    if parts.is_empty() {
        return Err(format!("无效的相对路径：{raw}"));
    }
    Ok(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_paths_and_rejects_traversal() {
        assert_eq!(
            normalize_rel_path("./cn_dicts\\rime_ice.dict.yaml").unwrap(),
            "cn_dicts/rime_ice.dict.yaml"
        );
        assert!(normalize_rel_path("../secret.yaml").is_err());
        assert!(normalize_rel_path("a/../../b").is_err());
        assert!(normalize_rel_path("/etc/passwd").is_err());
        assert!(normalize_rel_path("").is_err());
    }

    #[test]
    fn detects_user_data_files() {
        assert!(is_user_data_file("custom_phrase.txt"));
        assert!(is_user_data_file("custom_phrase_double.txt"));
        assert!(is_user_data_file("default.custom.yaml"));
        assert!(is_user_data_file("rime_ice.custom.yaml"));
        assert!(is_user_data_file("user.yaml"));
        assert!(!is_user_data_file("rime_ice.schema.yaml"));
        assert!(!is_user_data_file("cn_dicts/8105.dict.yaml"));
    }
}
