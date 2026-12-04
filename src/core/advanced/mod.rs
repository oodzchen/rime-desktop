mod controls;
mod discovery;
mod flatten;
mod i18n;
mod save;

use std::path::PathBuf;

use serde_yaml_ng::Value;

pub use crate::core::advanced::controls::load_advanced_fields;
pub use crate::core::advanced::discovery::discover_advanced_files;
pub use crate::core::advanced::flatten::format_flow_yaml;
pub use crate::core::advanced::save::{
    compile_pending_edits, ensure_openable_file, save_advanced_file_edits,
};
#[allow(unused_imports)]
pub use crate::core::yaml_io::parse_rime_yaml_lenient;

/// Where edits for an advanced YAML file should be persisted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdvancedSaveTarget {
    /// Target file is `<name>.custom.yaml` inside `user_dir`, saved under top-level `patch:`.
    DirectPatchFile(String),
    /// Target file is a direct plain YAML file inside `user_dir` (e.g., `user.yaml`).
    DirectPlainFile(String),
    /// Target file is an upstream/preset YAML; edits are routed into `patch:` of `<stem>.custom.yaml` in `user_dir`.
    RouteToCustomPatch(String),
}

/// Metadata for a single editable YAML file listed in the Advanced tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvancedFileEntry {
    pub id: String,
    pub filename: String,
    pub display_label: String,
    pub source_path: Option<PathBuf>,
    pub open_path: PathBuf,
    pub save_target: AdvancedSaveTarget,
    pub exists_on_disk: bool,
    pub is_shared_preset: bool,
    pub patch_target_filename: String,
}

/// A selectable option backing a Radio or Dropdown control, pairing raw YAML value with Chinese text.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldOption {
    pub value: Value,
    pub label_zh: String,
}

/// UI control representation for a flattened Rime configuration field.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldControl {
    Radio {
        options: [FieldOption; 2],
        selected_b: bool,
    },
    Select {
        options: Vec<FieldOption>,
        selected_index: usize,
    },
    Int {
        value: i32,
        min: i32,
        max: i32,
    },
    Text {
        value: String,
        is_complex_yaml: bool,
    },
}

/// A single `label : control` entry shown in the Advanced form.
#[derive(Debug, Clone, PartialEq)]
pub struct AdvancedFieldItem {
    pub yaml_key: String,
    pub label_zh: String,
    pub section_zh: String,
    pub control: FieldControl,
}

/// Unsaved user modification in the Advanced form.
#[derive(Debug, Clone, PartialEq)]
pub enum PendingAdvancedEdit {
    Typed(Value),
    RawText(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::{FrontendKind, RimeProfile};
    use serde_yaml_ng::Number;
    use std::collections::{HashMap, HashSet};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rime_desktop_adv_{label}_{nonce}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_rime_ice_tab_containing_yaml_leniently() {
        let raw = r#"schema:
  schema_id: double_pinyin_flypy
  name: 小鹤双拼
menu:
  page_size: 5
pin_cand_filter:
  - d	的  # comment with spaces
  - q	去
"#;
        let val = parse_rime_yaml_lenient(raw).expect("lenient parser should handle literal tabs");
        let seq = val
            .get("pin_cand_filter")
            .and_then(|v| v.as_sequence())
            .expect("pin_cand_filter should parse as sequence");
        assert_eq!(seq.len(), 2);
        assert_eq!(seq[0].as_str(), Some("d\t的"));
        assert_eq!(seq[1].as_str(), Some("q\t去"));
    }

    #[test]
    fn maps_keys_to_unique_chinese_labels() {
        let root = make_temp_dir("labels");
        let user_dir = root.join("user");
        fs::create_dir_all(&user_dir).unwrap();
        fs::write(
            user_dir.join("sample.schema.yaml"),
            r#"schema:
  schema_id: sample
  name: 示例方案
switches:
  - name: ascii_mode
    reset: 0
    states: [中文, 英文]
  - name: full_shape
    states: [半角, 全角]
style:
  horizontal: true
  custom_xyz_flag: false
"#,
        )
        .unwrap();

        let profile = RimeProfile {
            frontend: FrontendKind::Fcitx5,
            label: "test".into(),
            user_dir,
            shared_dirs: vec![],
            exists: true,
        };
        let files = discover_advanced_files(&profile, "sample");
        let schema_entry = files
            .iter()
            .find(|f| f.filename == "sample.schema.yaml")
            .expect("sample.schema.yaml discovered");
        let fields = load_advanced_fields(&profile, schema_entry, &[]).expect("fields load");

        let mut labels = HashSet::new();
        for f in &fields {
            assert!(
                !f.label_zh.trim().is_empty(),
                "empty zh label for {}",
                f.yaml_key
            );
            assert!(
                labels.insert(f.label_zh.clone()),
                "duplicate label {} for {}",
                f.label_zh,
                f.yaml_key
            );
        }
        assert!(
            fields
                .iter()
                .any(|f| f.yaml_key == "schema/name" && f.label_zh == "方案名称")
        );
        assert!(fields.iter().any(|f| f.yaml_key == "switches/@0/reset"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn saves_base_schema_edit_into_custom_patch_without_mutating_upstream() {
        let root = make_temp_dir("save_route");
        let user_dir = root.join("user");
        let shared_dir = root.join("shared");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&shared_dir).unwrap();

        let shared_schema_path = shared_dir.join("flypy.schema.yaml");
        let original_shared =
            "schema:\n  schema_id: flypy\n  name: 小鹤双拼\nmenu:\n  page_size: 5\n";
        fs::write(&shared_schema_path, original_shared).unwrap();

        let profile = RimeProfile {
            frontend: FrontendKind::Fcitx5,
            label: "test".into(),
            user_dir: user_dir.clone(),
            shared_dirs: vec![shared_dir],
            exists: true,
        };

        let files = discover_advanced_files(&profile, "flypy");
        let schema_entry = files
            .iter()
            .find(|f| f.filename == "flypy.schema.yaml")
            .unwrap()
            .clone();
        assert_eq!(
            schema_entry.save_target,
            AdvancedSaveTarget::RouteToCustomPatch("flypy.custom.yaml".into())
        );

        let mut pending = HashMap::new();
        pending.insert(
            "menu/page_size".into(),
            PendingAdvancedEdit::Typed(Value::Number(Number::from(9))),
        );
        let compiled = compile_pending_edits(&pending).unwrap();
        save_advanced_file_edits(&profile, &schema_entry, &compiled).unwrap();

        assert_eq!(
            fs::read_to_string(&shared_schema_path).unwrap(),
            original_shared
        );
        let custom_content = fs::read_to_string(user_dir.join("flypy.custom.yaml")).unwrap();
        assert!(custom_content.contains("patch:"));
        assert!(custom_content.contains("menu/page_size: 9"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn assigns_official_dropdowns_radios_and_spinboxes() {
        let root = make_temp_dir("typed_controls");
        let user_dir = root.join("user");
        fs::create_dir_all(&user_dir).unwrap();

        fs::write(
            user_dir.join("default.yaml"),
            r#"menu:
  page_size: 5
ascii_composer:
  good_old_caps_lock: true
  switch_key:
    Shift_L: inline_ascii
    Caps_Lock: clear
"#,
        )
        .unwrap();

        fs::write(
            user_dir.join("test_schema.schema.yaml"),
            r#"schema:
  schema_id: test_schema
  name: 测试方案
switches:
  - name: ascii_mode
    reset: 1
    states: [中文, 英文]
traditionalize:
  tips: char
reverse_lookup:
  tips: 〔笔画〕
"#,
        )
        .unwrap();

        fs::write(
            user_dir.join("weasel.yaml"),
            r#"show_notifications: option_list
style:
  color_scheme: nord
  horizontal: false
preset_color_schemes:
  nord:
    name: "远山／Nord"
  aqua:
    name: "碧水／Aqua"
"#,
        )
        .unwrap();

        let profile = RimeProfile {
            frontend: FrontendKind::Weasel,
            label: "test".into(),
            user_dir,
            shared_dirs: vec![],
            exists: true,
        };
        let files = discover_advanced_files(&profile, "test_schema");

        let default_entry = files.iter().find(|f| f.filename == "default.yaml").unwrap();
        let default_fields = load_advanced_fields(&profile, default_entry, &[]).unwrap();

        let shift_l = default_fields
            .iter()
            .find(|f| f.yaml_key == "ascii_composer/switch_key/Shift_L")
            .unwrap();
        match &shift_l.control {
            FieldControl::Select {
                options,
                selected_index,
            } => {
                assert_eq!(options.len(), 7);
                assert_eq!(
                    options[*selected_index].label_zh,
                    "临时英文模式 (inline_ascii)"
                );
            }
            other => panic!("expected Select for Shift_L, got {other:?}"),
        }

        let page_size = default_fields
            .iter()
            .find(|f| f.yaml_key == "menu/page_size")
            .unwrap();
        assert_eq!(
            page_size.control,
            FieldControl::Int {
                value: 5,
                min: 1,
                max: 10
            }
        );

        let schema_entry = files
            .iter()
            .find(|f| f.filename == "test_schema.schema.yaml")
            .unwrap();
        let schema_fields = load_advanced_fields(&profile, schema_entry, &[]).unwrap();

        let sw0 = schema_fields
            .iter()
            .find(|f| f.yaml_key == "switches/@0/reset")
            .unwrap();
        match &sw0.control {
            FieldControl::Radio {
                options,
                selected_b,
            } => {
                assert_eq!(options[0].label_zh, "中文 (0)");
                assert_eq!(options[1].label_zh, "英文 (1)");
                assert!(*selected_b);
            }
            other => panic!("expected Radio for switches/@0/reset, got {other:?}"),
        }

        let trad_tips = schema_fields
            .iter()
            .find(|f| f.yaml_key == "traditionalize/tips")
            .unwrap();
        assert!(matches!(trad_tips.control, FieldControl::Select { .. }));

        let rev_tips = schema_fields
            .iter()
            .find(|f| f.yaml_key == "reverse_lookup/tips")
            .unwrap();
        assert!(matches!(rev_tips.control, FieldControl::Text { .. }));

        let weasel_entry = files.iter().find(|f| f.filename == "weasel.yaml").unwrap();
        let weasel_fields = load_advanced_fields(&profile, weasel_entry, &[]).unwrap();
        let notif = weasel_fields
            .iter()
            .find(|f| f.yaml_key == "show_notifications")
            .unwrap();
        match &notif.control {
            FieldControl::Select {
                options,
                selected_index,
            } => {
                assert_eq!(options.len(), 3);
                assert_eq!(
                    options[*selected_index].label_zh,
                    "仅方案开头选项通知 (option_list)"
                );
            }
            other => panic!("expected Select for show_notifications, got {other:?}"),
        }

        let scheme = weasel_fields
            .iter()
            .find(|f| f.yaml_key == "style/color_scheme")
            .unwrap();
        match &scheme.control {
            FieldControl::Select {
                options,
                selected_index,
            } => {
                assert_eq!(options[*selected_index].label_zh, "远山／Nord (nord)");
            }
            other => panic!("expected Select for style/color_scheme, got {other:?}"),
        }

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn preserves_custom_unlisted_enum_value_without_loss() {
        let root = make_temp_dir("custom_enum");
        let user_dir = root.join("user");
        fs::create_dir_all(&user_dir).unwrap();
        fs::write(
            user_dir.join("default.yaml"),
            "speller:\n  auto_clear: weird_custom_mode\n",
        )
        .unwrap();

        let profile = RimeProfile {
            frontend: FrontendKind::Fcitx5,
            label: "test".into(),
            user_dir,
            shared_dirs: vec![],
            exists: true,
        };
        let files = discover_advanced_files(&profile, "");
        let default_entry = files.iter().find(|f| f.filename == "default.yaml").unwrap();
        let fields = load_advanced_fields(&profile, default_entry, &[]).unwrap();
        let auto_clear = fields
            .iter()
            .find(|f| f.yaml_key == "speller/auto_clear")
            .unwrap();

        match &auto_clear.control {
            FieldControl::Select {
                options,
                selected_index,
            } => {
                assert_eq!(options.len(), 5);
                assert_eq!(*selected_index, 4);
                assert_eq!(
                    options[*selected_index].value,
                    Value::String("weird_custom_mode".into())
                );
                assert!(options[*selected_index].label_zh.contains("当前自定义值"));
            }
            other => panic!("expected Select preserving custom value, got {other:?}"),
        }

        let _ = fs::remove_dir_all(root);
    }
}
