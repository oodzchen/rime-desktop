use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml_ng::{Mapping, Value};

use crate::core::advanced::flatten::parse_edited_value;
use crate::core::advanced::i18n::yaml_key_to_zh_label;
use crate::core::advanced::{AdvancedFileEntry, AdvancedSaveTarget, PendingAdvancedEdit};
use crate::core::types::RimeProfile;
use crate::core::yaml_io::{CustomPatchDoc, load_yaml_mapping_strict, save_yaml_with_backup};

/// Persists edited fields for `entry` back to disk safely (`patch:` or user YAML with backup).
pub fn save_advanced_file_edits(
    profile: &RimeProfile,
    entry: &AdvancedFileEntry,
    edits: &BTreeMap<String, Value>,
) -> Result<Option<PathBuf>, String> {
    if edits.is_empty() {
        return Ok(None);
    }

    match &entry.save_target {
        AdvancedSaveTarget::DirectPatchFile(target_name)
        | AdvancedSaveTarget::RouteToCustomPatch(target_name) => {
            save_edits_to_patch_file(&profile.user_dir, target_name, edits)
        }
        AdvancedSaveTarget::DirectPlainFile(target_name) => {
            save_edits_to_plain_file(&profile.user_dir, target_name, edits)
        }
    }
}

fn save_edits_to_patch_file(
    user_dir: &Path,
    custom_filename: &str,
    edits: &BTreeMap<String, Value>,
) -> Result<Option<PathBuf>, String> {
    let target_path = user_dir.join(custom_filename);
    let mut doc = CustomPatchDoc::from_file_strict(&target_path)?;
    let patch_map = doc.patch_mut();

    for (yaml_key, val) in edits {
        apply_patch_entry(patch_map, yaml_key, val.clone());
    }

    let content = doc.render_managed_checked(custom_filename)?;
    save_yaml_with_backup(user_dir, custom_filename, &content)
}

fn apply_patch_entry(patch_map: &mut Mapping, yaml_key: &str, val: Value) {
    let segments: Vec<&str> = yaml_key.split('/').filter(|s| !s.is_empty()).collect();
    for split_idx in (1..segments.len()).rev() {
        let prefix = segments[..split_idx].join("/");
        let prefix_key = Value::String(prefix);
        if matches!(patch_map.get(&prefix_key), Some(Value::Mapping(_)))
            && let Some(Value::Mapping(sub_map)) = patch_map.get_mut(&prefix_key)
        {
            set_nested_mapping_path(sub_map, &segments[split_idx..], val);
            return;
        }
    }

    patch_map.insert(Value::String(yaml_key.to_string()), val);
}

fn set_nested_mapping_path(map: &mut Mapping, segments: &[&str], val: Value) {
    if segments.is_empty() {
        return;
    }
    if segments.len() == 1 {
        map.insert(Value::String(segments[0].to_string()), val);
        return;
    }
    let key = Value::String(segments[0].to_string());
    if !matches!(map.get(&key), Some(Value::Mapping(_))) {
        map.insert(key.clone(), Value::Mapping(Mapping::new()));
    }
    if let Some(Value::Mapping(child)) = map.get_mut(&key) {
        set_nested_mapping_path(child, &segments[1..], val);
    }
}

fn save_edits_to_plain_file(
    user_dir: &Path,
    filename: &str,
    edits: &BTreeMap<String, Value>,
) -> Result<Option<PathBuf>, String> {
    let target_path = user_dir.join(filename);
    let mut root_map = load_yaml_mapping_strict(&target_path)?;

    for (yaml_key, val) in edits {
        let segments: Vec<&str> = yaml_key.split('/').filter(|s| !s.is_empty()).collect();
        set_nested_mapping_path(&mut root_map, &segments, val.clone());
    }

    let content = serde_yaml_ng::to_string(&Value::Mapping(root_map))
        .map_err(|err| format!("序列化 {filename} 失败：{err}"))?;
    save_yaml_with_backup(user_dir, filename, &content)
}

/// Ensures a user-owned `.custom.yaml` file exists on disk before launching an external editor.
pub fn ensure_openable_file(
    profile: &RimeProfile,
    entry: &AdvancedFileEntry,
) -> Result<PathBuf, String> {
    if entry.open_path.is_file() {
        return Ok(entry.open_path.clone());
    }
    if let Some(src) = &entry.source_path
        && src.is_file()
    {
        return Ok(src.clone());
    }
    match &entry.save_target {
        AdvancedSaveTarget::DirectPatchFile(target_name) => {
            fs::create_dir_all(&profile.user_dir).map_err(|err| {
                format!("创建用户目录 {} 失败：{err}", profile.user_dir.display())
            })?;
            let path = profile.user_dir.join(target_name);
            if !path.exists() {
                fs::write(&path, "patch:\n")
                    .map_err(|err| format!("初始化 {} 失败：{err}", path.display()))?;
            }
            Ok(path)
        }
        _ => Err(format!(
            "找不到可打开的配置文件：{}",
            entry.open_path.display()
        )),
    }
}

/// Validates and compiles all pending UI edits (`Typed` or `RawText`) for persistence.
pub fn compile_pending_edits(
    pending: &HashMap<String, PendingAdvancedEdit>,
) -> Result<BTreeMap<String, Value>, String> {
    let mut compiled = BTreeMap::new();
    for (yaml_key, edit) in pending {
        let parsed = match edit {
            PendingAdvancedEdit::Typed(v) => v.clone(),
            PendingAdvancedEdit::RawText(text_val) => {
                parse_edited_value(text_val).map_err(|err| {
                    let zh = yaml_key_to_zh_label(yaml_key);
                    format!("字段“{zh}”({yaml_key}) 的值无效：{err}")
                })?
            }
        };
        compiled.insert(yaml_key.clone(), parsed);
    }
    Ok(compiled)
}
