use crate::core::config::RimeConfigState;
use chrono::Local;
use serde_yaml_ng::{Mapping, Value};
use std::fs;
use std::path::{Path, PathBuf};

/// Renders `default.custom.yaml` by merging managed static settings into the existing
/// file (if any) while preserving all unmanaged keys.
pub fn render_custom_yaml(existing_raw: Option<&str>, state: &RimeConfigState) -> String {
    let mut root_map = existing_raw
        .and_then(|s| serde_yaml_ng::from_str::<Value>(s).ok())
        .and_then(|v| v.as_mapping().cloned())
        .unwrap_or_default();

    let mut patch_map = root_map
        .get(Value::String("patch".into()))
        .and_then(Value::as_mapping)
        .cloned()
        .unwrap_or_default();

    remove_managed_aliases(&mut patch_map, state.schema_modified);

    // 0. schema_list (updated when user changed active schema)
    if state.schema_modified && !state.schema_list.is_empty() {
        let schema_seq: Vec<Value> = state
            .schema_list
            .iter()
            .map(|id| {
                let mut m = Mapping::new();
                m.insert(Value::String("schema".into()), Value::String(id.clone()));
                Value::Mapping(m)
            })
            .collect();
        patch_map.insert(Value::String("schema_list".into()), Value::Sequence(schema_seq));
    }

    // 1. menu/page_size
    patch_map.insert(
        Value::String("menu/page_size".into()),
        Value::Number(serde_yaml_ng::Number::from(state.page_size.clamp(1, 10))),
    );

    // 2. switcher/hotkeys
    let hotkey_seq: Vec<Value> = state
        .switcher_hotkeys
        .iter()
        .map(|k| Value::String(k.clone()))
        .collect();
    patch_map.insert(
        Value::String("switcher/hotkeys".into()),
        Value::Sequence(hotkey_seq),
    );

    // 3. punctuator/digit_separators vs digit_separator_action
    if state.digit_separator_ascii {
        patch_map.insert(
            Value::String("punctuator/digit_separators".into()),
            Value::String(",.:".into()),
        );
    } else {
        patch_map.insert(
            Value::String("punctuator/digit_separator_action".into()),
            Value::String("commit".into()),
        );
    }

    // 4. ascii_composer
    patch_map.insert(
        Value::String("ascii_composer/good_old_caps_lock".into()),
        Value::Bool(state.good_old_caps_lock),
    );
    let mut switch_key_map = Mapping::new();
    for (k, v) in [
        ("Caps_Lock", &state.caps_lock),
        ("Shift_L", &state.shift_l),
        ("Shift_R", &state.shift_r),
        ("Control_L", &state.control_l),
        ("Control_R", &state.control_r),
    ] {
        switch_key_map.insert(Value::String(k.into()), Value::String(v.clone()));
    }
    patch_map.insert(
        Value::String("ascii_composer/switch_key".into()),
        Value::Mapping(switch_key_map),
    );

    // 5. key_binder/bindings/+ (only emitted when non-empty)
    if !state.extra_bindings.is_empty() {
        let bindings_seq: Vec<Value> = state
            .extra_bindings
            .iter()
            .map(|rule| {
                let mut m = Mapping::new();
                m.insert(Value::String("when".into()), Value::String(rule.when.clone()));
                m.insert(
                    Value::String("accept".into()),
                    Value::String(rule.accept.clone()),
                );
                m.insert(
                    Value::String(rule.action_kind.clone()),
                    Value::String(rule.action_value.clone()),
                );
                Value::Mapping(m)
            })
            .collect();
        patch_map.insert(
            Value::String("key_binder/bindings/+".into()),
            Value::Sequence(bindings_seq),
        );
    }

    root_map.insert(Value::String("patch".into()), Value::Mapping(patch_map));

    let body = serde_yaml_ng::to_string(&Value::Mapping(root_map))
        .unwrap_or_else(|_| "patch: {}\n".to_string());
    format!("# Managed by Rime Desktop (unmanaged keys are preserved)\n{body}")
}

/// Renders `<schema_id>.custom.yaml` updating only candidate spelling-hint settings
/// while preserving all unmanaged user patches (never injects `switches/@N/reset`).
pub fn render_schema_spelling_hints_yaml(
    existing_raw: Option<&str>,
    show_spelling_hints: bool,
) -> String {
    let mut root_map = existing_raw
        .and_then(|s| serde_yaml_ng::from_str::<Value>(s).ok())
        .and_then(|v| v.as_mapping().cloned())
        .unwrap_or_default();

    let mut patch_map = root_map
        .get(Value::String("patch".into()))
        .and_then(Value::as_mapping)
        .cloned()
        .unwrap_or_default();

    patch_map.remove(Value::String("translator/spelling_hints".into()));
    patch_map.remove(Value::String("translator/always_show_comments".into()));
    remove_nested_key(&mut patch_map, &["translator", "spelling_hints"]);
    remove_nested_key(&mut patch_map, &["translator", "always_show_comments"]);

    patch_map.insert(
        Value::String("translator/spelling_hints".into()),
        Value::Number(serde_yaml_ng::Number::from(if show_spelling_hints {
            8
        } else {
            0
        })),
    );
    patch_map.insert(
        Value::String("translator/always_show_comments".into()),
        Value::Bool(show_spelling_hints),
    );

    root_map.insert(Value::String("patch".into()), Value::Mapping(patch_map));

    let body = serde_yaml_ng::to_string(&Value::Mapping(root_map))
        .unwrap_or_else(|_| "patch: {}\n".to_string());
    format!("# Managed by Rime Desktop (unmanaged keys are preserved)\n{body}")
}

fn remove_managed_aliases(patch: &mut Mapping, include_schema_list: bool) {
    if include_schema_list {
        patch.remove(Value::String("schema_list".into()));
    }
    for key in [
        "menu/page_size",
        "switcher/hotkeys",
        "punctuator/digit_separators",
        "punctuator/digit_separator_action",
        "ascii_composer/good_old_caps_lock",
        "ascii_composer/switch_key",
        "ascii_composer/switch_key/Caps_Lock",
        "ascii_composer/switch_key/Shift_L",
        "ascii_composer/switch_key/Shift_R",
        "ascii_composer/switch_key/Control_L",
        "ascii_composer/switch_key/Control_R",
        "key_binder/bindings/+",
    ] {
        patch.remove(Value::String(key.into()));
    }

    remove_nested_key(patch, &["menu", "page_size"]);
    remove_nested_key(patch, &["switcher", "hotkeys"]);
    remove_nested_key(patch, &["punctuator", "digit_separators"]);
    remove_nested_key(patch, &["punctuator", "digit_separator_action"]);
    remove_nested_key(patch, &["ascii_composer", "good_old_caps_lock"]);
    remove_nested_key(patch, &["ascii_composer", "switch_key"]);
}

fn remove_nested_key(map: &mut Mapping, path: &[&str]) {
    if path.len() != 2 {
        return;
    }
    let parent_key = Value::String(path[0].into());
    let child_key = Value::String(path[1].into());
    let mut should_remove_parent = false;
    if let Some(Value::Mapping(sub)) = map.get_mut(&parent_key) {
        sub.remove(&child_key);
        if sub.is_empty() {
            should_remove_parent = true;
        }
    }
    if should_remove_parent {
        map.remove(&parent_key);
    }
}

/// Atomically writes a named YAML file in `user_dir` with a timestamped backup first.
pub fn save_yaml_with_backup(
    user_dir: &Path,
    filename: &str,
    new_content: &str,
) -> Result<Option<PathBuf>, String> {
    fs::create_dir_all(user_dir)
        .map_err(|e| format!("无法创建 Rime 配置目录 {}：{e}", user_dir.display()))?;

    let target = user_dir.join(filename);
    let mut backup_path = None;

    if target.is_file() {
        let backup_dir = user_dir.join(".rime-desktop-backups");
        fs::create_dir_all(&backup_dir).map_err(|e| format!("无法创建备份目录：{e}"))?;
        let ts = Local::now().format("%Y%m%d-%H%M%S");
        let stem = filename.trim_end_matches(".yaml");
        let dst = backup_dir.join(format!("{stem}.{ts}.yaml"));
        fs::copy(&target, &dst).map_err(|e| format!("备份现有配置失败：{e}"))?;
        backup_path = Some(dst);
    }

    let tmp = user_dir.join(format!(".{filename}.tmp"));
    fs::write(&tmp, new_content).map_err(|e| format!("写入临时文件失败：{e}"))?;
    fs::rename(&tmp, &target).map_err(|e| format!("保存 {filename} 失败：{e}"))?;

    Ok(backup_path)
}

pub fn save_custom_yaml(
    user_dir: &Path,
    new_content: &str,
) -> Result<Option<PathBuf>, String> {
    save_yaml_with_backup(user_dir, "default.custom.yaml", new_content)
}

/// Updates only `var/previously_selected_schema` inside `user.yaml` when the active schema changed.
pub fn save_previously_selected_schema(user_dir: &Path, schema_id: &str) -> Result<(), String> {
    if schema_id.is_empty() {
        return Ok(());
    }
    let path = user_dir.join("user.yaml");
    let mut root_map = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_yaml_ng::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_mapping().cloned())
        .unwrap_or_default();

    let mut var_map = root_map
        .get(Value::String("var".into()))
        .and_then(Value::as_mapping)
        .cloned()
        .unwrap_or_default();

    var_map.insert(
        Value::String("previously_selected_schema".into()),
        Value::String(schema_id.to_string()),
    );
    root_map.insert(Value::String("var".into()), Value::Mapping(var_map));

    let body = serde_yaml_ng::to_string(&Value::Mapping(root_map))
        .map_err(|e| format!("序列化 user.yaml 失败：{e}"))?;
    let tmp = user_dir.join(".user.yaml.tmp");
    fs::write(&tmp, body).map_err(|e| format!("写入 user.yaml 临时文件失败：{e}"))?;
    fs::rename(&tmp, &path).map_err(|e| format!("保存 user.yaml 失败：{e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::{load_effective_config, KeyBindingRule};

    #[test]
    fn preserves_schema_list_and_promotes_selected_schema() {
        let existing = r#"
patch:
  schema_list:
    - schema: luna_pinyin_simp
    - schema: double_pinyin_flypy
  menu/page_size: 9
  custom_user_flag: true
  ascii_composer/switch_key:
    Shift_L: commit_code
  switcher/hotkeys:
    - F4
  key_binder/bindings/+:
    - { when: has_menu, accept: Control+n, send: Page_Down }
"#;
        let tmp_dir = std::env::temp_dir().join("rime_desktop_unit_test_6");
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();
        fs::write(tmp_dir.join("default.custom.yaml"), existing).unwrap();

        let mut cfg = load_effective_config(&tmp_dir, &[]);
        assert_eq!(cfg.page_size, 9);
        assert_eq!(cfg.active_schema, "luna_pinyin_simp");

        cfg.select_active_schema("rime_ice".to_string());
        cfg.page_size = 7;
        cfg.digit_separator_ascii = false;
        cfg.extra_bindings
            .push(KeyBindingRule::new("has_menu", "Control+p", "send", "Page_Up"));

        let rendered = render_custom_yaml(Some(existing), &cfg);
        assert!(rendered.contains("custom_user_flag: true"));
        assert!(rendered.contains("rime_ice"));
        assert!(rendered.contains("menu/page_size: 7"));
        assert!(rendered.contains("punctuator/digit_separator_action: commit"));

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn updates_spelling_hints_without_touching_switches() {
        let existing = r#"
patch:
  emoji_suggestion:
    opencc_config: emoji.json
  translator/spelling_hints: 8
  translator/always_show_comments: true
"#;
        let out = render_schema_spelling_hints_yaml(Some(existing), false);
        assert!(out.contains("emoji_suggestion"));
        assert!(!out.contains("switches/@"));
        assert!(out.contains("translator/spelling_hints: 0"));
        assert!(out.contains("translator/always_show_comments: false"));
    }
}
