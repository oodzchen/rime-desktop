use chrono::Local;
use serde_yaml_ng::{Mapping, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const MANAGED_HEADER: &str = "# Managed by Rime Desktop (unmanaged keys are preserved)\n";

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Returns the application cache root directory under the OS cache folder.
pub fn cache_root_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("rime-desktop")
}

/// Converts a package identifier into a filesystem-safe directory fragment.
pub fn sanitize_id_for_dir(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Atomically writes `content` to `target` via a unique same-directory temporary file and rename.
pub fn write_atomic(target: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建目录 {} 失败：{e}", parent.display()))?;
    }

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".{file_name}.{}.{seq}.tmp", std::process::id());
    let tmp = match target.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(parent) => parent.join(tmp_name),
        None => PathBuf::from(tmp_name),
    };

    if let Err(e) = fs::write(&tmp, content) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("写入临时文件 {} 失败：{e}", tmp.display()));
    }
    if let Err(e) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("保存 {} 失败：{e}", target.display()));
    }
    Ok(())
}

/// Copies an existing `filename` in `user_dir` into `.rime-desktop-backups/` with a timestamp.
pub fn backup_file_timestamped(user_dir: &Path, filename: &str) -> Result<Option<PathBuf>, String> {
    let target = user_dir.join(filename);
    if !target.is_file() {
        return Ok(None);
    }
    let backup_dir = user_dir.join(".rime-desktop-backups");
    fs::create_dir_all(&backup_dir).map_err(|e| format!("无法创建备份目录：{e}"))?;
    let ts = Local::now().format("%Y%m%d-%H%M%S");
    let stem = filename.trim_end_matches(".yaml");
    let dst = backup_dir.join(format!("{stem}.{ts}.yaml"));
    fs::copy(&target, &dst).map_err(|e| format!("备份现有配置失败：{e}"))?;
    Ok(Some(dst))
}

/// Atomically writes a named YAML file in `user_dir` with a timestamped backup first.
pub fn save_yaml_with_backup(
    user_dir: &Path,
    filename: &str,
    new_content: &str,
) -> Result<Option<PathBuf>, String> {
    fs::create_dir_all(user_dir)
        .map_err(|e| format!("无法创建 Rime 配置目录 {}：{e}", user_dir.display()))?;

    let backup_path = backup_file_timestamped(user_dir, filename)?;
    let target = user_dir.join(filename);
    write_atomic(&target, new_content)?;
    Ok(backup_path)
}

/// Parses Rime YAML leniently in memory, quoting unquoted scalars that contain literal `\t`
/// characters (such as `pin_cand_filter` entries like `- d\t的` in community `rime-ice` files).
pub fn parse_rime_yaml_lenient(raw: &str) -> Result<Value, String> {
    match serde_yaml_ng::from_str::<Value>(raw) {
        Ok(v) => Ok(v),
        Err(first_err) => {
            if !raw.contains('\t') {
                return Err(first_err.to_string());
            }
            let sanitized = sanitize_unquoted_tabs_for_yaml(raw);
            serde_yaml_ng::from_str::<Value>(&sanitized).map_err(|err| err.to_string())
        }
    }
}

fn sanitize_unquoted_tabs_for_yaml(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 64);
    for line in raw.split_inclusive('\n') {
        let has_nl = line.ends_with('\n');
        let body = line.trim_end_matches(['\r', '\n']);
        if body.contains('\t')
            && let Some(fixed) = rewrite_tabbed_scalar_line(body)
        {
            out.push_str(&fixed);
            if has_nl {
                out.push('\n');
            }
            continue;
        }
        out.push_str(line);
    }
    out
}

fn rewrite_tabbed_scalar_line(line: &str) -> Option<String> {
    let trimmed_start = line.trim_start();
    if trimmed_start.starts_with('#') {
        return None;
    }

    let indent_len = line.len() - trimmed_start.len();
    if let Some(rest) = trimmed_start.strip_prefix("- ") {
        let (scalar, comment) = split_unquoted_yaml_comment(rest);
        let scalar_trimmed = scalar.trim();
        if scalar_trimmed.contains('\t') && !is_quoted_scalar(scalar_trimmed) {
            let quoted = serde_json::to_string(scalar_trimmed).ok()?;
            let mut rebuilt = format!("{}- {}", &line[..indent_len], quoted);
            if !comment.is_empty() {
                rebuilt.push_str("  ");
                rebuilt.push_str(comment);
            }
            return Some(rebuilt);
        }
    }

    if let Some(colon_idx) = trimmed_start.find(": ") {
        let key_part = &trimmed_start[..colon_idx + 2];
        let val_part = &trimmed_start[colon_idx + 2..];
        let (scalar, comment) = split_unquoted_yaml_comment(val_part);
        let scalar_trimmed = scalar.trim();
        if scalar_trimmed.contains('\t') && !is_quoted_scalar(scalar_trimmed) {
            let quoted = serde_json::to_string(scalar_trimmed).ok()?;
            let mut rebuilt = format!("{}{}{}", &line[..indent_len], key_part, quoted);
            if !comment.is_empty() {
                rebuilt.push_str("  ");
                rebuilt.push_str(comment);
            }
            return Some(rebuilt);
        }
    }

    None
}

fn is_quoted_scalar(s: &str) -> bool {
    (s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\''))
}

fn split_unquoted_yaml_comment(s: &str) -> (&str, &str) {
    let bytes = s.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;

    for (i, &b) in bytes.iter().enumerate() {
        if in_double {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            continue;
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                return (&s[..i], &s[i..]);
            }
            _ => {}
        }
    }
    (s, "")
}

/// Looks up a path inside a Rime YAML mapping, supporting both slash-flattened keys
/// (e.g. `"menu/page_size"`) and nested sub-mappings (`menu: { page_size: ... }`).
pub fn lookup_patch_path<'a>(map: &'a Mapping, segments: &[&str]) -> Option<&'a Value> {
    if segments.is_empty() {
        return None;
    }
    let joined = segments.join("/");
    if let Some(v) = map.get(joined.as_str()) {
        return Some(v);
    }
    for split in (1..segments.len()).rev() {
        let prefix = segments[..split].join("/");
        if let Some(sub) = map.get(prefix.as_str()).and_then(Value::as_mapping)
            && let Some(v) = lookup_patch_path(sub, &segments[split..])
        {
            return Some(v);
        }
    }
    None
}

/// Reads a YAML file strictly and returns its root mapping (empty if absent or blank).
pub fn load_yaml_mapping_strict(path: &Path) -> Result<Mapping, String> {
    if !path.is_file() {
        return Ok(Mapping::new());
    }
    let raw =
        fs::read_to_string(path).map_err(|err| format!("读取 {} 失败：{err}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Mapping::new());
    }
    match parse_rime_yaml_lenient(&raw)? {
        Value::Mapping(m) => Ok(m),
        Value::Null => Ok(Mapping::new()),
        _ => Err(format!(
            "{} 根节点不是 YAML 映射，无法合并保存。",
            path.display()
        )),
    }
}

/// Helper for non-destructive read-modify-render of Rime `*.custom.yaml` files (`patch:` root).
pub struct CustomPatchDoc {
    root_map: Mapping,
    patch_map: Mapping,
}

impl CustomPatchDoc {
    /// Parses an existing YAML string leniently, falling back to an empty mapping if invalid or absent.
    pub fn from_raw(existing_raw: Option<&str>) -> Self {
        let mut root_map = existing_raw
            .and_then(|s| parse_rime_yaml_lenient(s).ok())
            .and_then(|v| match v {
                Value::Mapping(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default();

        let patch_map = match root_map.remove("patch") {
            Some(Value::Mapping(m)) => m,
            _ => Mapping::new(),
        };

        Self {
            root_map,
            patch_map,
        }
    }

    /// Reads an existing YAML file strictly (returns an error if present and malformed or non-mapping).
    pub fn from_file_strict(path: &Path) -> Result<Self, String> {
        let mut root_map = load_yaml_mapping_strict(path)?;
        let patch_map = match root_map.remove("patch") {
            Some(Value::Mapping(m)) => m,
            _ => Mapping::new(),
        };
        Ok(Self {
            root_map,
            patch_map,
        })
    }

    pub fn patch_mut(&mut self) -> &mut Mapping {
        &mut self.patch_map
    }

    /// Appends a top-level `__patch:` entry `{ "patch/+": { "__include": include_ref } }`
    /// idempotently, migrating any legacy `patch/__include` string entry losslessly first.
    pub fn append_top_level_include_patch(&mut self, include_ref: &str) {
        let legacy = self
            .patch_map
            .remove("__include")
            .and_then(|v| match v {
                Value::String(s) => Some(s),
                _ => None,
            })
            .filter(|s| !s.trim().is_empty());

        let patch_key = Value::String("__patch".into());
        let mut seq = match self.root_map.remove(&patch_key) {
            Some(Value::Sequence(s)) => s,
            Some(single) => vec![single],
            None => Vec::new(),
        };

        if let Some(leg) = legacy {
            push_unique_include_patch(&mut seq, &leg);
        }
        push_unique_include_patch(&mut seq, include_ref);

        self.root_map.insert(patch_key, Value::Sequence(seq));
    }

    pub fn render_managed(mut self) -> String {
        if !self.patch_map.is_empty() || !self.root_map.contains_key("__patch") {
            self.root_map.insert(
                Value::String("patch".into()),
                Value::Mapping(self.patch_map),
            );
        }
        let body = serde_yaml_ng::to_string(&Value::Mapping(self.root_map))
            .unwrap_or_else(|_| "patch: {}\n".to_string());
        format!("{MANAGED_HEADER}{body}")
    }

    pub fn render_managed_checked(mut self, filename: &str) -> Result<String, String> {
        if !self.patch_map.is_empty() || !self.root_map.contains_key("__patch") {
            self.root_map.insert(
                Value::String("patch".into()),
                Value::Mapping(self.patch_map),
            );
        }
        let body = serde_yaml_ng::to_string(&Value::Mapping(self.root_map))
            .map_err(|err| format!("序列化 {filename} 失败：{err}"))?;
        Ok(format!("{MANAGED_HEADER}{body}"))
    }
}

fn push_unique_include_patch(seq: &mut Vec<Value>, include_ref: &str) {
    let mut inner = Mapping::new();
    inner.insert(
        Value::String("__include".into()),
        Value::String(include_ref.to_string()),
    );
    let mut entry = Mapping::new();
    entry.insert(Value::String("patch/+".into()), Value::Mapping(inner));
    let entry_val = Value::Mapping(entry);

    let already_present = seq.iter().any(|existing| {
        if existing == &entry_val {
            return true;
        }
        if let Value::String(s) = existing
            && s == include_ref
        {
            return true;
        }
        if let Value::Mapping(m) = existing
            && let Some(Value::Mapping(sub)) = m.get("patch/+")
            && sub.get("__include").and_then(Value::as_str) == Some(include_ref)
        {
            return true;
        }
        false
    });

    if !already_present {
        seq.push(entry_val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_atomically_without_leaving_temp_files() {
        let tmp = std::env::temp_dir().join("rime_desktop_atomic_write_test");
        let _ = fs::remove_dir_all(&tmp);
        let target = tmp.join("nested").join("test.yaml");

        write_atomic(&target, "patch:\n  menu/page_size: 5\n").unwrap();
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            "patch:\n  menu/page_size: 5\n"
        );

        write_atomic(&target, "patch:\n  menu/page_size: 7\n").unwrap();
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            "patch:\n  menu/page_size: 7\n"
        );

        let entries: Vec<_> = fs::read_dir(target.parent().unwrap())
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(entries.len(), 1);
        let _ = fs::remove_dir_all(&tmp);
    }
}
