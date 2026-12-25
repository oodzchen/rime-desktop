use crate::core::config::RimeConfigState;
use crate::core::yaml_io::{CustomPatchDoc, parse_rime_yaml_lenient, write_atomic};
use serde_yaml_ng::{Mapping, Value};
use std::fs;
use std::path::{Path, PathBuf};

pub use crate::core::yaml_io::save_yaml_with_backup;

/// Renders `default.custom.yaml` by merging managed static settings into the existing
/// file (if any) while preserving all unmanaged keys.
pub fn render_custom_yaml(existing_raw: Option<&str>, state: &RimeConfigState) -> String {
    let mut doc = CustomPatchDoc::from_raw(existing_raw);
    let patch_map = doc.patch_mut();

    remove_managed_aliases(patch_map, state.schema_modified);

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
        patch_map.insert(
            Value::String("schema_list".into()),
            Value::Sequence(schema_seq),
        );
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
                m.insert(
                    Value::String("when".into()),
                    Value::String(rule.when.clone()),
                );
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

    doc.render_managed()
}

/// Renders `<schema_id>.custom.yaml`, optionally updating spelling hints and/or
/// modified `switches/@N/reset` default entries while preserving all unmanaged keys.
pub fn render_schema_custom_yaml(
    existing_raw: Option<&str>,
    show_spelling_hints: Option<bool>,
    switch_resets: &[(usize, i32)],
) -> String {
    let mut doc = CustomPatchDoc::from_raw(existing_raw);
    let patch_map = doc.patch_mut();

    if let Some(show) = show_spelling_hints {
        patch_map.remove("translator/spelling_hints");
        patch_map.remove("translator/always_show_comments");
        remove_nested_key(patch_map, &["translator", "spelling_hints"]);
        remove_nested_key(patch_map, &["translator", "always_show_comments"]);

        patch_map.insert(
            Value::String("translator/spelling_hints".into()),
            Value::Number(serde_yaml_ng::Number::from(if show { 8 } else { 0 })),
        );
        patch_map.insert(
            Value::String("translator/always_show_comments".into()),
            Value::Bool(show),
        );
    }

    for &(idx, reset_val) in switch_resets {
        let key_str = format!("switches/@{idx}/reset");
        patch_map.remove(key_str.as_str());
        let idx_seg = format!("@{idx}");
        if let Some(Value::Mapping(sw_map)) = patch_map.get_mut("switches") {
            remove_nested_key(sw_map, &[&idx_seg, "reset"]);
        }
        patch_map.insert(
            Value::String(key_str),
            Value::Number(serde_yaml_ng::Number::from(reset_val)),
        );
    }

    doc.render_managed()
}

/// Renders `<schema_id>.custom.yaml` updating only candidate spelling-hint settings
/// while preserving all unmanaged user patches (never injects `switches/@N/reset`).
#[allow(dead_code)]
pub fn render_schema_spelling_hints_yaml(
    existing_raw: Option<&str>,
    show_spelling_hints: bool,
) -> String {
    render_schema_custom_yaml(existing_raw, Some(show_spelling_hints), &[])
}

/// Renders frontend `.custom.yaml` (`weasel.custom.yaml`, `squirrel.custom.yaml`, `ibus_rime.custom.yaml`)
/// applying modified `style/*` patch entries while preserving all unmanaged keys.
pub fn render_frontend_custom_yaml(
    existing_raw: Option<&str>,
    entries: &[(String, Value)],
) -> String {
    let mut doc = CustomPatchDoc::from_raw(existing_raw);
    let patch_map = doc.patch_mut();

    for (key_path, val) in entries {
        if let Some(sub_key) = key_path.strip_prefix("style/")
            && let Some(Value::Mapping(style_map)) = patch_map.get_mut("style")
        {
            style_map.insert(Value::String(sub_key.to_string()), val.clone());
            continue;
        }
        patch_map.insert(Value::String(key_path.clone()), val.clone());
    }

    doc.render_managed()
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

#[derive(Debug, Clone, PartialEq)]
pub enum RecipePatchOp {
    /// Directly writes/merges key-value entries under `patch:` (e.g. `grammar`, `translator/contextual_suggestions`).
    SetKey { key: String, value: Value },
    /// Appends a single item to a list (corresponding to `<path>/@next` or `<path>/+`).
    AppendListItem { path: String, item: Value },
    /// Appends multiple items to a list (corresponding to `patch/+: { key: [..] }` or `key/+: [..]`).
    AppendListItems { path: String, items: Vec<Value> },
    /// Appends `{ "patch/+": { "__include": target } }` into top-level `__patch:` idempotently.
    IncludePatch { target: String },
}

fn append_unique_items(seq: &mut Vec<Value>, items: &[Value]) {
    for item in items {
        if !seq.contains(item) {
            seq.push(item.clone());
        }
    }
}

fn apply_append_list_items(patch_map: &mut Mapping, raw_path: &str, items: &[Value]) {
    let base_path = raw_path
        .strip_suffix("/@next")
        .or_else(|| raw_path.strip_suffix("/+"))
        .unwrap_or(raw_path);

    let base_key = Value::String(base_path.to_string());
    if let Some(Value::Sequence(existing_seq)) = patch_map.get_mut(&base_key) {
        append_unique_items(existing_seq, items);
        return;
    }

    let append_key = Value::String(format!("{base_path}/+"));
    let mut seq = patch_map
        .get(&append_key)
        .and_then(Value::as_sequence)
        .cloned()
        .unwrap_or_default();
    append_unique_items(&mut seq, items);
    patch_map.insert(append_key, Value::Sequence(seq));
}

/// Applies `plum` recipe `patch_files` operations non-destructively onto an existing
/// `*.custom.yaml` file while preserving all unmanaged top-level and `patch:` keys.
pub fn apply_recipe_patch_yaml(existing_raw: Option<&str>, ops: &[RecipePatchOp]) -> String {
    let mut doc = CustomPatchDoc::from_raw(existing_raw);

    for op in ops {
        match op {
            RecipePatchOp::IncludePatch { target } => {
                doc.append_top_level_include_patch(target);
            }
            RecipePatchOp::SetKey { key, value } => {
                if key == "__include"
                    && let Some(target) = value.as_str()
                {
                    doc.append_top_level_include_patch(target);
                    continue;
                }
                let patch_map = doc.patch_mut();
                if key == "schema_list"
                    && let Some(new_seq) = value.as_sequence()
                {
                    let schema_key = Value::String("schema_list".into());
                    if let Some(Value::Sequence(existing_seq)) = patch_map.get_mut(&schema_key) {
                        append_unique_items(existing_seq, new_seq);
                    } else {
                        patch_map.insert(schema_key, Value::Sequence(new_seq.clone()));
                    }
                    continue;
                }
                if let Some(base_path) = key.strip_suffix("/+")
                    && let Some(new_seq) = value.as_sequence()
                {
                    apply_append_list_items(patch_map, base_path, new_seq);
                    continue;
                }
                patch_map.insert(Value::String(key.clone()), value.clone());
            }
            RecipePatchOp::AppendListItem { path, item } => {
                apply_append_list_items(doc.patch_mut(), path, std::slice::from_ref(item));
            }
            RecipePatchOp::AppendListItems { path, items } => {
                apply_append_list_items(doc.patch_mut(), path, items);
            }
        }
    }

    doc.render_managed()
}

/// Updates `patch/schema_list` in `default.custom.yaml` to the given valid schema IDs
/// while preserving all other unmanaged keys, creating a timestamped backup first.
pub fn save_sanitized_schema_list(user_dir: &Path, valid_schemas: &[String]) -> Result<(), String> {
    let custom_path = user_dir.join("default.custom.yaml");
    let existing_raw = fs::read_to_string(&custom_path).ok();

    let mut doc = CustomPatchDoc::from_raw(existing_raw.as_deref());
    let patch_map = doc.patch_mut();

    patch_map.remove("schema_list");
    patch_map.remove("schema_list/+");

    let schema_seq: Vec<Value> = valid_schemas
        .iter()
        .map(|id| {
            let mut m = Mapping::new();
            m.insert(Value::String("schema".into()), Value::String(id.clone()));
            Value::Mapping(m)
        })
        .collect();
    patch_map.insert(
        Value::String("schema_list".into()),
        Value::Sequence(schema_seq),
    );

    let rendered = doc.render_managed();
    if existing_raw.as_deref().unwrap_or("").trim() == rendered.trim() {
        return Ok(());
    }
    save_yaml_with_backup(user_dir, "default.custom.yaml", &rendered)?;
    Ok(())
}

pub fn save_custom_yaml(user_dir: &Path, new_content: &str) -> Result<Option<PathBuf>, String> {
    save_yaml_with_backup(user_dir, "default.custom.yaml", new_content)
}

/// Atomically updates `var/previously_selected_schema` and/or `var/option/<name>` inside
/// `user.yaml` in a single read-modify-write pass while preserving all existing fields.
pub fn update_user_yaml(
    user_dir: &Path,
    selected_schema: Option<&str>,
    options: &[(String, bool)],
) -> Result<(), String> {
    let valid_schema = selected_schema.filter(|s| !s.is_empty());
    if valid_schema.is_none() && options.is_empty() {
        return Ok(());
    }

    let path = user_dir.join("user.yaml");
    let mut root_map = fs::read_to_string(&path)
        .ok()
        .and_then(|s| parse_rime_yaml_lenient(&s).ok())
        .and_then(|v| match v {
            Value::Mapping(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default();

    let mut var_map = match root_map.remove("var") {
        Some(Value::Mapping(m)) => m,
        _ => Mapping::new(),
    };

    if let Some(schema_id) = valid_schema {
        var_map.insert(
            Value::String("previously_selected_schema".into()),
            Value::String(schema_id.to_string()),
        );
    }

    if !options.is_empty() {
        let mut option_map = match var_map.remove("option") {
            Some(Value::Mapping(m)) => m,
            _ => Mapping::new(),
        };
        for (name, val) in options {
            option_map.insert(Value::String(name.clone()), Value::Bool(*val));
        }
        var_map.insert(Value::String("option".into()), Value::Mapping(option_map));
    }

    root_map.insert(Value::String("var".into()), Value::Mapping(var_map));

    let body = serde_yaml_ng::to_string(&Value::Mapping(root_map))
        .map_err(|e| format!("序列化 user.yaml 失败：{e}"))?;
    write_atomic(&path, &body)
}

/// Updates only `var/previously_selected_schema` inside `user.yaml` when the active schema changed.
pub fn save_previously_selected_schema(user_dir: &Path, schema_id: &str) -> Result<(), String> {
    update_user_yaml(user_dir, Some(schema_id), &[])
}

/// Updates `var/option/<name>` entries inside `user.yaml` while preserving all existing fields.
#[cfg(test)]
pub fn save_user_yaml_options(user_dir: &Path, updates: &[(String, bool)]) -> Result<(), String> {
    update_user_yaml(user_dir, None, updates)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::{KeyBindingRule, load_effective_config};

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
        cfg.extra_bindings.push(KeyBindingRule::new(
            "has_menu",
            "Control+p",
            "send",
            "Page_Up",
        ));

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

    #[test]
    fn recipe_patch_preserves_existing_and_appends_deduped_lists() {
        let existing = r#"
custom_top_note: keep_me
patch:
  menu/page_size: 7
  schema_list:
    - schema: luna_pinyin_simp
"#;
        let mut schema_entry = Mapping::new();
        schema_entry.insert(
            Value::String("schema".into()),
            Value::String("rime_ice".into()),
        );

        let mut dup_entry = Mapping::new();
        dup_entry.insert(
            Value::String("schema".into()),
            Value::String("luna_pinyin_simp".into()),
        );

        let mut grammar_map = Mapping::new();
        grammar_map.insert(
            Value::String("language".into()),
            Value::String("wanxiang-lts-zh-hans".into()),
        );

        let ops = vec![
            RecipePatchOp::AppendListItem {
                path: "schema_list/@next".into(),
                item: Value::Mapping(dup_entry),
            },
            RecipePatchOp::AppendListItem {
                path: "schema_list/@next".into(),
                item: Value::Mapping(schema_entry),
            },
            RecipePatchOp::SetKey {
                key: "grammar".into(),
                value: Value::Mapping(grammar_map),
            },
            RecipePatchOp::AppendListItem {
                path: "key_binder/bindings/@next".into(),
                item: Value::String("dummy_binding".into()),
            },
        ];

        let rendered = apply_recipe_patch_yaml(Some(existing), &ops);
        let parsed: Value = serde_yaml_ng::from_str(&rendered).unwrap();
        assert_eq!(parsed["custom_top_note"].as_str(), Some("keep_me"));
        let patch = parsed["patch"].as_mapping().unwrap();
        assert_eq!(patch["menu/page_size"].as_i64(), Some(7));
        let schemas = patch["schema_list"].as_sequence().unwrap();
        assert_eq!(schemas.len(), 2);
        assert_eq!(schemas[0]["schema"].as_str(), Some("luna_pinyin_simp"));
        assert_eq!(schemas[1]["schema"].as_str(), Some("rime_ice"));
        assert_eq!(
            patch["grammar"]["language"].as_str(),
            Some("wanxiang-lts-zh-hans")
        );
        let bindings = patch["key_binder/bindings/+"].as_sequence().unwrap();
        assert_eq!(bindings, &vec![Value::String("dummy_binding".into())]);
    }

    #[test]
    fn renders_switch_resets_and_updates_user_yaml_options_preserving_other_keys() {
        let existing_custom = r#"
patch:
  emoji_suggestion:
    opencc_config: emoji.json
"#;
        let out = render_schema_custom_yaml(Some(existing_custom), None, &[(1, 1), (3, 0)]);
        assert!(out.contains("emoji_suggestion"));
        assert!(out.contains("switches/@1/reset: 1"));
        assert!(out.contains("switches/@3/reset: 0"));

        let tmp = std::env::temp_dir().join("rime_desktop_user_yaml_opts_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(
            tmp.join("user.yaml"),
            r#"
var:
  previously_selected_schema: double_pinyin_flypy
  option:
    full_shape: false
"#,
        )
        .unwrap();

        save_user_yaml_options(
            &tmp,
            &[
                ("ascii_punct".to_string(), true),
                ("emoji".to_string(), false),
            ],
        )
        .unwrap();

        let saved: Value =
            serde_yaml_ng::from_str(&fs::read_to_string(tmp.join("user.yaml")).unwrap()).unwrap();
        assert_eq!(
            saved["var"]["previously_selected_schema"].as_str(),
            Some("double_pinyin_flypy")
        );
        assert_eq!(saved["var"]["option"]["full_shape"].as_bool(), Some(false));
        assert_eq!(saved["var"]["option"]["ascii_punct"].as_bool(), Some(true));
        assert_eq!(saved["var"]["option"]["emoji"].as_bool(), Some(false));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn renders_weasel_horizontal_patch_preserving_existing_keys() {
        let existing = r#"patch:
  style/font_face: "Microsoft YaHei"
  "app_options/cmd.exe/ascii_mode": true
"#;
        let rendered = render_frontend_custom_yaml(
            Some(existing),
            &[
                ("style/horizontal".to_string(), Value::Bool(true)),
                ("style/font_point".to_string(), Value::Number(16.into())),
            ],
        );
        let parsed: Value = serde_yaml_ng::from_str(&rendered).unwrap();
        assert_eq!(parsed["patch"]["style/horizontal"].as_bool(), Some(true));
        assert_eq!(parsed["patch"]["style/font_point"].as_i64(), Some(16));
        assert_eq!(
            parsed["patch"]["style/font_face"].as_str(),
            Some("Microsoft YaHei")
        );
        assert_eq!(
            parsed["patch"]["app_options/cmd.exe/ascii_mode"].as_bool(),
            Some(true)
        );
    }

    #[test]
    fn appends_top_level_include_patch_idempotently_and_migrates_legacy() {
        let existing = r#"
patch:
  __include: emoji_suggestion:/patch
  menu/page_size: 7
"#;
        let ops = vec![
            RecipePatchOp::IncludePatch {
                target: "grammar:/hans".into(),
            },
            RecipePatchOp::SetKey {
                key: "__include".into(),
                value: Value::String("grammar:/hans".into()),
            },
            RecipePatchOp::IncludePatch {
                target: "emoji_suggestion:/patch".into(),
            },
        ];

        let rendered = apply_recipe_patch_yaml(Some(existing), &ops);
        let parsed: Value = serde_yaml_ng::from_str(&rendered).unwrap();
        let top_patch = parsed["__patch"].as_sequence().unwrap();
        assert_eq!(top_patch.len(), 2);
        assert_eq!(
            top_patch[0]["patch/+"]["__include"].as_str(),
            Some("emoji_suggestion:/patch")
        );
        assert_eq!(
            top_patch[1]["patch/+"]["__include"].as_str(),
            Some("grammar:/hans")
        );
        let patch_map = parsed["patch"].as_mapping().unwrap();
        assert!(!patch_map.contains_key("__include"));
        assert_eq!(patch_map["menu/page_size"].as_i64(), Some(7));

        // Pure include file should not emit an empty `patch: {}`.
        let pure = apply_recipe_patch_yaml(
            None,
            &[RecipePatchOp::IncludePatch {
                target: "grammar:/hant".into(),
            }],
        );
        let pure_val: Value = serde_yaml_ng::from_str(&pure).unwrap();
        assert!(pure_val.get("patch").is_none());
        assert_eq!(
            pure_val["__patch"][0]["patch/+"]["__include"].as_str(),
            Some("grammar:/hant")
        );
    }
}
