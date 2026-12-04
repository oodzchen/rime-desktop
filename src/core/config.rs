use crate::core::types::{FrontendKind, RimeProfile};
use crate::core::yaml_io::{lookup_patch_path, parse_rime_yaml_lenient};
use serde_yaml_ng::{Mapping, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const ASCII_SWITCH_OPTION_SPECS: &[(&str, &str)] = &[
    ("commit_code", "提交编码并切英文"),
    ("commit_text", "提交候选词并切英文"),
    ("inline_ascii", "临时英文模式"),
    ("clear", "清除编码并切英文"),
    ("noop", "不处理"),
    ("set_ascii_mode", "切换到英文模式"),
    ("unset_ascii_mode", "切换到中文模式"),
];

pub const CAPS_LOCK_OPTION_SPECS: &[(&str, &str)] = &[
    ("clear", "清除编码并切英文"),
    ("commit_code", "提交编码并切英文"),
    ("commit_text", "提交候选词并切英文"),
    ("noop", "不处理"),
];

pub const KEY_BINDER_WHEN_SPECS: &[(&str, &str)] = &[
    ("has_menu", "有候选菜单时"),
    ("composing", "输入编码时"),
    ("paging", "翻页状态时"),
    ("always", "始终生效"),
];

pub const KEY_BINDER_ACTION_KIND_SPECS: &[(&str, &str)] = &[
    ("send", "发送按键"),
    ("toggle", "切换开关"),
    ("select", "切换方案"),
];

pub const IBUS_COLOR_SCHEMES: &[(&str, &str)] = &[
    ("", "系统默认无高亮"),
    ("aqua", "碧水 (aqua)"),
    ("azure", "青天 (azure)"),
    ("ink", "墨池 (ink)"),
    ("luna", "明月 (luna)"),
];

pub const MIRROR_PRESET_SPECS: &[(&str, &str)] = &[
    ("", "直连（无镜像）"),
    ("https://ghfast.top/", "ghfast.top"),
    ("https://gh-proxy.com/", "gh-proxy.com"),
];

pub const SEND_TARGETS: &[(&str, &str)] = &[
    ("Page_Up", "上一页"),
    ("Page_Down", "下一页"),
    ("Up", "上一个候选"),
    ("Down", "下一个候选"),
    ("Left", "光标左移"),
    ("Right", "光标右移"),
    ("Shift+Left", "左移一个音节"),
    ("Shift+Right", "右移一个音节"),
    ("Home", "移至开头"),
    ("End", "移至末尾"),
    ("BackSpace", "退格"),
    ("Delete", "删除"),
    ("Shift+Delete", "删除至末尾"),
    ("Return", "回车"),
    ("Escape", "退出编码"),
    ("space", "空格"),
    ("Tab", "制表符"),
    ("0", "数字 0"),
    ("1", "数字 1"),
    ("2", "数字 2"),
    ("3", "数字 3"),
    ("4", "数字 4"),
    ("5", "数字 5"),
    ("6", "数字 6"),
    ("7", "数字 7"),
    ("8", "数字 8"),
    ("9", "数字 9"),
];

pub const TOGGLE_TARGETS: &[(&str, &str)] = &[
    ("ascii_mode", "中英文模式"),
    ("ascii_punct", "中英文标点"),
    ("traditionalization", "简体与繁体"),
    ("full_shape", "全角与半角"),
    ("emoji", "Emoji 候选"),
    ("search_single_char", "仅单字模式"),
    ("simplification", "繁简转换"),
];

pub const SELECT_TARGETS: &[(&str, &str)] = &[(".next", "下一个方案"), (".prev", "上一个方案")];

pub fn targets_for_action_kind(kind: &str) -> &'static [(&'static str, &'static str)] {
    match kind {
        "send" => SEND_TARGETS,
        "toggle" => TOGGLE_TARGETS,
        "select" => SELECT_TARGETS,
        _ => SEND_TARGETS,
    }
}

pub fn target_label_zh(kind: &str, value: &str) -> String {
    for &(code, label) in targets_for_action_kind(kind) {
        if code == value {
            return label.to_string();
        }
    }
    value.to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyBindingRule {
    pub when: String,
    pub accept: String,
    pub action_kind: String,
    pub action_value: String,
}

impl KeyBindingRule {
    pub fn new(when: &str, accept: &str, action_kind: &str, action_value: &str) -> Self {
        Self {
            when: when.to_string(),
            accept: accept.to_string(),
            action_kind: action_kind.to_string(),
            action_value: action_value.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaSwitchBinding {
    /// Index in `<schema>.schema.yaml` `switches:` list (used for `switches/@{index}/reset`).
    pub index: usize,
    /// Single `name:` or mutually-exclusive `options: [...]` names.
    pub option_names: Vec<String>,
    /// True for `options: [...]` radio groups (e.g. `[zh_hant, zh_hans, ...]` or `[s2s, s2t, ...]`).
    pub is_group: bool,
    /// Reset index/value representing UI `false` (中文 / 中文标点 / 简体 / 表情关 / 半角 / 正常).
    pub off_reset: i32,
    /// Reset index/value representing UI `true` (英文 / 英文标点 / 繁体 / 表情开 / 全角 / 单字).
    pub on_reset: i32,
}

impl SchemaSwitchBinding {
    pub fn reset_value_for(&self, ui_enabled: bool) -> i32 {
        if ui_enabled {
            self.on_reset
        } else {
            self.off_reset
        }
    }

    pub fn ui_enabled_from_reset(&self, reset: i32) -> bool {
        if reset == self.off_reset {
            false
        } else if reset == self.on_reset {
            true
        } else {
            // Other variant indices in a traditional/simplified group (e.g. zh_hant_hk, s2tw) are Traditional.
            true
        }
    }

    pub fn user_yaml_updates(&self, ui_enabled: bool) -> Vec<(String, bool)> {
        let target_idx = self.reset_value_for(ui_enabled) as usize;
        if self.is_group {
            self.option_names
                .iter()
                .enumerate()
                .map(|(i, name)| (name.clone(), i == target_idx))
                .collect()
        } else if let Some(name) = self.option_names.first() {
            vec![(name.clone(), target_idx != 0)]
        } else {
            Vec::new()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SwitchSetting {
    pub supported: bool,
    pub enabled: bool,
    pub binding: Option<SchemaSwitchBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SchemaSwitchesState {
    /// false = 中文, true = 英文
    pub ascii_mode: SwitchSetting,
    /// false = 中文标点, true = 英文标点
    pub ascii_punct: SwitchSetting,
    /// false = 简体, true = 繁体 (normalized across schemas)
    pub traditional: SwitchSetting,
    /// true = 开启, false = 关闭
    pub emoji: SwitchSetting,
    /// false = 半角, true = 全角
    pub full_shape: SwitchSetting,
    /// false = 正常, true = 单字
    pub single_char: SwitchSetting,
}

impl SchemaSwitchesState {
    pub fn diff_modified(&self, initial: &Self) -> Vec<(SchemaSwitchBinding, bool)> {
        let mut out = Vec::new();
        for (cur, prev) in [
            (&self.ascii_mode, &initial.ascii_mode),
            (&self.ascii_punct, &initial.ascii_punct),
            (&self.traditional, &initial.traditional),
            (&self.emoji, &initial.emoji),
            (&self.full_shape, &initial.full_shape),
            (&self.single_char, &initial.single_char),
        ] {
            if cur.supported
                && cur.enabled != prev.enabled
                && let Some(binding) = &cur.binding
            {
                out.push((binding.clone(), cur.enabled));
            }
        }
        out
    }

    /// Exports `var/option/<name>` updates for all supported switches so `user.yaml`
    /// stays aligned with configured schema defaults on deploy.
    pub fn all_user_yaml_updates(&self) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        for cur in [
            &self.ascii_mode,
            &self.ascii_punct,
            &self.traditional,
            &self.emoji,
            &self.full_shape,
            &self.single_char,
        ] {
            if cur.supported
                && let Some(binding) = &cur.binding
            {
                out.extend(binding.user_yaml_updates(cur.enabled));
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColorSchemeOption {
    pub id: String,
    pub label_zh: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FrontendStyleState {
    pub supported: bool,
    pub custom_filename: String,
    pub uses_candidate_list_layout: bool,
    pub horizontal: bool,
    pub inline_preedit: bool,
    pub color_scheme: String,
    pub color_scheme_options: Vec<ColorSchemeOption>,
    pub supports_font_point: bool,
    pub font_point: i32,
    pub is_weasel: bool,
    pub paging_on_scroll: bool,
    pub display_tray_icon: bool,
}

impl FrontendStyleState {
    pub fn diff_patch_entries(&self, initial: &Self) -> Vec<(String, Value)> {
        if !self.supported {
            return Vec::new();
        }
        let mut out = Vec::new();
        if self.horizontal != initial.horizontal {
            if self.uses_candidate_list_layout {
                out.push((
                    "style/candidate_list_layout".to_string(),
                    Value::String(if self.horizontal { "linear" } else { "stacked" }.to_string()),
                ));
            } else {
                out.push(("style/horizontal".to_string(), Value::Bool(self.horizontal)));
            }
        }
        if self.inline_preedit != initial.inline_preedit {
            out.push((
                "style/inline_preedit".to_string(),
                Value::Bool(self.inline_preedit),
            ));
        }
        if self.color_scheme != initial.color_scheme {
            let val = if self.color_scheme.is_empty() {
                Value::Null
            } else {
                Value::String(self.color_scheme.clone())
            };
            out.push(("style/color_scheme".to_string(), val));
        }
        if self.supports_font_point && self.font_point != initial.font_point {
            out.push((
                "style/font_point".to_string(),
                Value::Number(self.font_point.clamp(6, 72).into()),
            ));
        }
        if self.is_weasel && self.paging_on_scroll != initial.paging_on_scroll {
            out.push((
                "style/paging_on_scroll".to_string(),
                Value::Bool(self.paging_on_scroll),
            ));
        }
        if self.is_weasel && self.display_tray_icon != initial.display_tray_icon {
            out.push((
                "style/display_tray_icon".to_string(),
                Value::Bool(self.display_tray_icon),
            ));
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RimeConfigState {
    pub active_schema: String,
    pub schema_list: Vec<String>,
    pub schema_modified: bool,
    pub page_size: i32,
    pub switcher_hotkeys: Vec<String>,
    /// true = 数字后输入 , . : 接数字时直出英文标点 (如 3.14 / 10:30)
    pub digit_separator_ascii: bool,
    /// true = 候选词显示全拼提示 (translator/spelling_hints > 0), false = 关闭
    pub show_spelling_hints: bool,
    pub switches: SchemaSwitchesState,
    pub frontend_style: FrontendStyleState,
    pub good_old_caps_lock: bool,
    pub caps_lock: String,
    pub shift_l: String,
    pub shift_r: String,
    pub control_l: String,
    pub control_r: String,
    pub extra_bindings: Vec<KeyBindingRule>,
}

impl Default for RimeConfigState {
    fn default() -> Self {
        Self {
            active_schema: String::new(),
            schema_list: Vec::new(),
            schema_modified: false,
            page_size: 5,
            switcher_hotkeys: vec!["F4".to_string()],
            digit_separator_ascii: true,
            show_spelling_hints: true,
            switches: SchemaSwitchesState::default(),
            frontend_style: FrontendStyleState::default(),
            good_old_caps_lock: true,
            caps_lock: "clear".to_string(),
            shift_l: "commit_code".to_string(),
            shift_r: "noop".to_string(),
            control_l: "noop".to_string(),
            control_r: "noop".to_string(),
            extra_bindings: Vec::new(),
        }
    }
}

impl RimeConfigState {
    /// Selects a new active schema, placing it at index 0 of `schema_list` without dropping others.
    pub fn select_active_schema(&mut self, schema_id: String) {
        if self.active_schema == schema_id && self.schema_list.first() == Some(&schema_id) {
            return;
        }
        self.active_schema = schema_id.clone();
        self.schema_list.retain(|s| s != &schema_id);
        self.schema_list.insert(0, schema_id);
        self.schema_modified = true;
    }

    pub fn primary_switcher_hotkey(&self) -> String {
        self.switcher_hotkeys.first().cloned().unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default)]
pub struct SchemaSettings {
    pub show_spelling_hints: bool,
    pub switches: SchemaSwitchesState,
}

#[derive(Debug, Clone)]
pub struct EffectiveConfigBundle {
    pub config: RimeConfigState,
    pub existing_custom_raw: Option<String>,
}

/// Loads effective static Rime configuration by layering `default.custom.yaml`'s `patch:`
/// on top of `default.yaml`, plus active schema's spelling-hint and switch settings.
/// Reads `default.custom.yaml` and `user.yaml` once and optionally prefers `runtime_active_schema`.
pub fn load_effective_config_bundle(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
    runtime_active_schema: Option<&str>,
) -> EffectiveConfigBundle {
    let mut state = RimeConfigState::default();

    if let Some(default_val) = read_default_yaml(user_dir, shared_dirs) {
        apply_base_default(&mut state, &default_val);
    }

    let custom_path = user_dir.join("default.custom.yaml");
    let existing_custom_raw = fs::read_to_string(&custom_path).ok();
    if let Some(raw) = existing_custom_raw.as_deref()
        && let Ok(custom_val) = parse_rime_yaml_lenient(raw)
        && let Some(patch) = custom_val.get("patch").and_then(Value::as_mapping)
    {
        apply_patch(&mut state, patch);
    }

    let user_yaml = read_user_yaml_data(user_dir);
    if let Some(live) = runtime_active_schema.filter(|s| !s.is_empty()) {
        state.active_schema = live.to_string();
    } else if let Some(prev) = user_yaml.previously_selected_schema {
        state.active_schema = prev;
    } else if let Some(first) = state.schema_list.first() {
        state.active_schema = first.clone();
    }

    if !state.active_schema.is_empty() {
        let settings = load_schema_settings_with_user_opts(
            user_dir,
            shared_dirs,
            &state.active_schema,
            &user_yaml.options,
        );
        state.show_spelling_hints = settings.show_spelling_hints;
        state.switches = settings.switches;
    }

    state.page_size = state.page_size.clamp(1, 10);
    EffectiveConfigBundle {
        config: state,
        existing_custom_raw,
    }
}

/// Loads effective static Rime configuration by layering `default.custom.yaml`'s `patch:`
/// on top of `default.yaml`, plus active schema's spelling-hint setting.
pub fn load_effective_config(user_dir: &Path, shared_dirs: &[PathBuf]) -> RimeConfigState {
    load_effective_config_bundle(user_dir, shared_dirs, None).config
}

/// Loads both spelling-hint setting and default switches for `schema_id` in a single I/O pass.
pub fn load_schema_settings(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
    schema_id: &str,
) -> SchemaSettings {
    let user_yaml = read_user_yaml_data(user_dir);
    load_schema_settings_with_user_opts(user_dir, shared_dirs, schema_id, &user_yaml.options)
}

/// Reads effective candidate spelling-hint setting (`translator/spelling_hints` &
/// `translator/always_show_comments`) for a specific schema.
#[allow(dead_code)]
pub fn load_spelling_hints(user_dir: &Path, shared_dirs: &[PathBuf], schema_id: &str) -> bool {
    load_schema_settings_with_user_opts(user_dir, shared_dirs, schema_id, &HashMap::new())
        .show_spelling_hints
}

#[derive(Default)]
struct UserYamlData {
    previously_selected_schema: Option<String>,
    options: HashMap<String, bool>,
}

fn read_user_yaml_data(user_dir: &Path) -> UserYamlData {
    let mut data = UserYamlData::default();
    let Ok(raw) = fs::read_to_string(user_dir.join("user.yaml")) else {
        return data;
    };
    let Ok(doc) = parse_rime_yaml_lenient(&raw) else {
        return data;
    };
    let Some(var) = doc.get("var") else {
        return data;
    };
    data.previously_selected_schema = var
        .get("previously_selected_schema")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(opts) = var.get("option").and_then(Value::as_mapping) {
        for (k, v) in opts {
            if let (Some(name), Some(val)) = (k.as_str(), v.as_bool()) {
                data.options.insert(name.to_string(), val);
            }
        }
    }
    data
}

#[derive(Clone, Copy)]
enum SwitchSlot {
    AsciiMode,
    AsciiPunct,
    Traditional,
    Emoji,
    FullShape,
    SingleChar,
}

fn read_schema_raw(user_dir: &Path, shared_dirs: &[PathBuf], schema_id: &str) -> Option<String> {
    let fname = format!("{schema_id}.schema.yaml");
    let user_p = user_dir.join(&fname);
    if let Ok(raw) = fs::read_to_string(&user_p) {
        return Some(raw);
    }
    for shared in shared_dirs {
        let p = shared.join(&fname);
        if let Ok(raw) = fs::read_to_string(&p) {
            return Some(raw);
        }
    }
    None
}

fn extract_switches_from_doc_or_raw(doc: Option<&Value>, raw: &str) -> Option<Vec<Value>> {
    if let Some(seq) = doc
        .and_then(|d| d.get("switches"))
        .and_then(Value::as_sequence)
    {
        return Some(seq.clone());
    }

    // Fallback: isolate the top-level `switches:` block if unrelated sections fail to parse.
    let mut block = String::new();
    let mut in_switches = false;
    for line in raw.lines() {
        if !in_switches {
            if line.trim_end() == "switches:" {
                in_switches = true;
                block.push_str(line);
                block.push('\n');
            }
        } else {
            let trimmed = line.trim();
            if !trimmed.is_empty()
                && !trimmed.starts_with('#')
                && !line.starts_with(' ')
                && !line.starts_with('\t')
                && !trimmed.starts_with('-')
            {
                break;
            }
            block.push_str(line);
            block.push('\n');
        }
    }
    if !in_switches {
        return None;
    }
    let parsed = parse_rime_yaml_lenient(&block).ok()?;
    parsed.get("switches").and_then(Value::as_sequence).cloned()
}

fn classify_switch_item(idx: usize, item: &Mapping) -> Option<(SwitchSlot, SchemaSwitchBinding)> {
    if let Some(name) = item
        .get(Value::String("name".into()))
        .and_then(Value::as_str)
    {
        let name = name.trim();
        let (slot, off_reset, on_reset) = match name {
            "ascii_mode" => (SwitchSlot::AsciiMode, 0, 1),
            "ascii_punct" => (SwitchSlot::AsciiPunct, 0, 1),
            "traditionalization" => (SwitchSlot::Traditional, 0, 1),
            "simplification" | "zh_simp" | "transcription" => (SwitchSlot::Traditional, 1, 0),
            "emoji" | "emoji_suggestion" => (SwitchSlot::Emoji, 0, 1),
            "full_shape" => (SwitchSlot::FullShape, 0, 1),
            "search_single_char" | "char_priority" => (SwitchSlot::SingleChar, 0, 1),
            _ => return None,
        };
        return Some((
            slot,
            SchemaSwitchBinding {
                index: idx,
                option_names: vec![name.to_string()],
                is_group: false,
                off_reset,
                on_reset,
            },
        ));
    }

    if let Some(opts_seq) = item
        .get(Value::String("options".into()))
        .and_then(Value::as_sequence)
    {
        let names: Vec<String> = opts_seq
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_string())
            .collect();
        let simp_idx = names
            .iter()
            .position(|n| matches!(n.as_str(), "s2s" | "zh_simp" | "zh_hans" | "simp"));
        let trad_idx = names
            .iter()
            .position(|n| matches!(n.as_str(), "s2t" | "zh_trad" | "zh_hant" | "trad"));
        if let (Some(si), Some(ti)) = (simp_idx, trad_idx) {
            return Some((
                SwitchSlot::Traditional,
                SchemaSwitchBinding {
                    index: idx,
                    option_names: names,
                    is_group: true,
                    off_reset: si as i32,
                    on_reset: ti as i32,
                },
            ));
        }
    }

    None
}

fn extract_included_schema_id(doc: Option<&Value>, raw: &str) -> Option<String> {
    let inc = doc
        .and_then(|d| d.get("__include"))
        .and_then(Value::as_str)
        .map(str::trim)
        .or_else(|| {
            raw.lines().find_map(|line| {
                line.trim()
                    .strip_prefix("__include:")
                    .map(|s| s.trim().trim_matches(|c| c == '"' || c == '\''))
            })
        })?;
    let file_part = inc.split(':').next()?.trim();
    let id = file_part
        .trim_end_matches(".schema.yaml")
        .trim_end_matches(".schema")
        .trim();
    if id.is_empty() {
        None
    } else {
        Some(id.to_string())
    }
}

fn collect_inline_resets_from_map(map: &Mapping, out: &mut HashMap<usize, i32>) {
    for (k, v) in map {
        let Some(key_str) = k.as_str() else {
            continue;
        };
        if let Some(rest) = key_str.strip_prefix("switches/@")
            && let Some(idx_str) = rest.strip_suffix("/reset")
            && let (Ok(idx), Some(n)) = (idx_str.parse::<usize>(), v.as_i64())
        {
            out.insert(idx, n as i32);
        }
    }
}

fn extract_inline_switch_resets(doc: Option<&Value>) -> HashMap<usize, i32> {
    let mut out = HashMap::new();
    let Some(patch_val) = doc.and_then(|d| d.get("__patch")) else {
        return out;
    };
    match patch_val {
        Value::Mapping(m) => collect_inline_resets_from_map(m, &mut out),
        Value::Sequence(seq) => {
            for item in seq {
                if let Some(m) = item.as_mapping() {
                    collect_inline_resets_from_map(m, &mut out);
                }
            }
        }
        _ => {}
    }
    out
}

fn read_built_switches_sequence(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
    schema_id: &str,
) -> Option<Vec<Value>> {
    let fname = format!("{schema_id}.schema.yaml");
    let user_built = user_dir.join("build").join(&fname);
    if let Ok(raw) = fs::read_to_string(user_built) {
        let doc = parse_rime_yaml_lenient(&raw).ok();
        if let Some(seq) = extract_switches_from_doc_or_raw(doc.as_ref(), &raw) {
            return Some(seq);
        }
    }
    for shared in shared_dirs {
        let p = shared.join("build").join(&fname);
        if let Ok(raw) = fs::read_to_string(p) {
            let doc = parse_rime_yaml_lenient(&raw).ok();
            if let Some(seq) = extract_switches_from_doc_or_raw(doc.as_ref(), &raw) {
                return Some(seq);
            }
        }
    }
    None
}

struct ResolvedSchemaTree {
    root_doc: Option<Value>,
    switches_seq: Option<Vec<Value>>,
    inline_resets: HashMap<usize, i32>,
}

fn resolve_schema_tree(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
    schema_id: &str,
    depth: usize,
) -> ResolvedSchemaTree {
    if depth > 4 {
        return ResolvedSchemaTree {
            root_doc: None,
            switches_seq: None,
            inline_resets: HashMap::new(),
        };
    }

    if let Some(raw) = read_schema_raw(user_dir, shared_dirs, schema_id) {
        let doc = parse_rime_yaml_lenient(&raw).ok();
        let inline_resets = extract_inline_switch_resets(doc.as_ref());
        if let Some(seq) = extract_switches_from_doc_or_raw(doc.as_ref(), &raw) {
            return ResolvedSchemaTree {
                root_doc: doc,
                switches_seq: Some(seq),
                inline_resets,
            };
        }
        if let Some(parent_id) = extract_included_schema_id(doc.as_ref(), &raw)
            && parent_id != schema_id
        {
            let mut parent = resolve_schema_tree(user_dir, shared_dirs, &parent_id, depth + 1);
            parent.inline_resets.extend(inline_resets);
            if doc.is_some() {
                parent.root_doc = doc;
            }
            return parent;
        }
        return ResolvedSchemaTree {
            root_doc: doc,
            switches_seq: read_built_switches_sequence(user_dir, shared_dirs, schema_id),
            inline_resets,
        };
    }

    ResolvedSchemaTree {
        root_doc: None,
        switches_seq: read_built_switches_sequence(user_dir, shared_dirs, schema_id),
        inline_resets: HashMap::new(),
    }
}

fn load_schema_settings_with_user_opts(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
    schema_id: &str,
    user_options: &HashMap<String, bool>,
) -> SchemaSettings {
    let mut show_hints = true;
    let tree = resolve_schema_tree(user_dir, shared_dirs, schema_id, 0);

    if let Some(translator) = tree
        .root_doc
        .as_ref()
        .and_then(|d| d.get("translator"))
        .and_then(Value::as_mapping)
    {
        if let Some(hints) = translator.get("spelling_hints").and_then(Value::as_i64) {
            show_hints = hints > 0;
        }
        if let Some(always) = translator
            .get("always_show_comments")
            .and_then(Value::as_bool)
            && !always
        {
            show_hints = false;
        }
    }

    let custom_patch: Option<Mapping> =
        fs::read_to_string(user_dir.join(format!("{schema_id}.custom.yaml")))
            .ok()
            .and_then(|s| parse_rime_yaml_lenient(&s).ok())
            .and_then(|doc| doc.get("patch").and_then(Value::as_mapping).cloned());

    if let Some(patch) = custom_patch.as_ref() {
        if let Some(hints) =
            lookup_patch_path(patch, &["translator", "spelling_hints"]).and_then(Value::as_i64)
        {
            show_hints = hints > 0;
        }
        if let Some(always) = lookup_patch_path(patch, &["translator", "always_show_comments"])
            .and_then(Value::as_bool)
            && !always
        {
            show_hints = false;
        }
    }

    let mut switches = SchemaSwitchesState::default();
    if let Some(switches_seq) = tree.switches_seq {
        for (idx, val) in switches_seq.iter().enumerate() {
            let Some(item_map) = val.as_mapping() else {
                continue;
            };
            let Some((slot, binding)) = classify_switch_item(idx, item_map) else {
                continue;
            };

            let target = match slot {
                SwitchSlot::AsciiMode => &mut switches.ascii_mode,
                SwitchSlot::AsciiPunct => &mut switches.ascii_punct,
                SwitchSlot::Traditional => &mut switches.traditional,
                SwitchSlot::Emoji => &mut switches.emoji,
                SwitchSlot::FullShape => &mut switches.full_shape,
                SwitchSlot::SingleChar => &mut switches.single_char,
            };
            if target.supported {
                continue;
            }

            let idx_seg = format!("@{idx}");
            let custom_reset = custom_patch
                .as_ref()
                .and_then(|p| lookup_patch_path(p, &["switches", &idx_seg, "reset"]))
                .and_then(Value::as_i64)
                .map(|n| n as i32);

            let inline_reset = tree.inline_resets.get(&idx).copied();

            let schema_reset = item_map
                .get("reset")
                .and_then(Value::as_i64)
                .map(|n| n as i32);

            let user_opt_reset = if binding.is_group {
                binding
                    .option_names
                    .iter()
                    .position(|name| user_options.get(name).copied() == Some(true))
                    .map(|pos| pos as i32)
            } else {
                binding
                    .option_names
                    .first()
                    .and_then(|name| user_options.get(name).copied())
                    .map(|b| if b { 1 } else { 0 })
            };

            let effective_reset = custom_reset
                .or(inline_reset)
                .or(schema_reset)
                .or(user_opt_reset)
                .unwrap_or(0);

            target.supported = true;
            target.enabled = binding.ui_enabled_from_reset(effective_reset);
            target.binding = Some(binding);
        }
    }

    SchemaSettings {
        show_spelling_hints: show_hints,
        switches,
    }
}

/// Loads default switch states for `schema_id` following `librime` precedence:
/// `<schema>.custom.yaml` (`switches/@N/reset`) -> child `__patch` -> `<schema>.schema.yaml` (`reset`) -> `user.yaml` (`var/option`) -> `0`.
#[allow(dead_code)]
pub fn load_schema_switches(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
    schema_id: &str,
) -> SchemaSwitchesState {
    load_schema_settings(user_dir, shared_dirs, schema_id).switches
}

fn read_default_yaml(user_dir: &Path, shared_dirs: &[PathBuf]) -> Option<Value> {
    let user_default = user_dir.join("default.yaml");
    if let Ok(raw) = fs::read_to_string(&user_default)
        && let Ok(val) = parse_rime_yaml_lenient(&raw)
    {
        return Some(val);
    }
    for shared in shared_dirs {
        let p = shared.join("default.yaml");
        if let Ok(raw) = fs::read_to_string(&p)
            && let Ok(val) = parse_rime_yaml_lenient(&raw)
        {
            return Some(val);
        }
    }
    None
}

fn apply_base_default(state: &mut RimeConfigState, doc: &Value) {
    if let Some(list) = doc.get("schema_list").and_then(parse_schema_list)
        && !list.is_empty()
    {
        state.schema_list = list;
    }
    if let Some(n) = doc
        .get("menu")
        .and_then(|m| m.get("page_size"))
        .and_then(Value::as_i64)
    {
        state.page_size = n as i32;
    }
    if let Some(switcher) = doc.get("switcher")
        && let Some(keys) = switcher.get("hotkeys").and_then(parse_string_list)
    {
        state.switcher_hotkeys = keys;
    }
    if let Some(punct) = doc.get("punctuator") {
        if let Some(action) = punct.get("digit_separator_action").and_then(Value::as_str) {
            state.digit_separator_ascii = action != "commit";
        } else if let Some(seps) = punct.get("digit_separators").and_then(Value::as_str) {
            state.digit_separator_ascii = !seps.is_empty();
        }
    }
    if let Some(ac) = doc.get("ascii_composer") {
        if let Some(b) = ac.get("good_old_caps_lock").and_then(Value::as_bool) {
            state.good_old_caps_lock = b;
        }
        if let Some(sk) = ac.get("switch_key").and_then(Value::as_mapping) {
            apply_switch_key_map(state, sk);
        }
    }
}

fn apply_patch(state: &mut RimeConfigState, patch: &Mapping) {
    if let Some(list) = lookup_patch_path(patch, &["schema_list"]).and_then(parse_schema_list)
        && !list.is_empty()
    {
        state.schema_list = list;
    }

    if let Some(n) = lookup_patch_path(patch, &["menu", "page_size"]).and_then(Value::as_i64) {
        state.page_size = n as i32;
    }

    if let Some(keys) =
        lookup_patch_path(patch, &["switcher", "hotkeys"]).and_then(parse_string_list)
    {
        state.switcher_hotkeys = keys;
    }

    if let Some(action) =
        lookup_patch_path(patch, &["punctuator", "digit_separator_action"]).and_then(Value::as_str)
    {
        state.digit_separator_ascii = action != "commit";
    } else if let Some(seps) =
        lookup_patch_path(patch, &["punctuator", "digit_separators"]).and_then(Value::as_str)
    {
        state.digit_separator_ascii = !seps.is_empty();
    }

    if let Some(b) =
        lookup_patch_path(patch, &["ascii_composer", "good_old_caps_lock"]).and_then(Value::as_bool)
    {
        state.good_old_caps_lock = b;
    }

    if let Some(sk) =
        lookup_patch_path(patch, &["ascii_composer", "switch_key"]).and_then(Value::as_mapping)
    {
        apply_switch_key_map(state, sk);
    }

    for (key, target) in [
        ("Caps_Lock", &mut state.caps_lock),
        ("Shift_L", &mut state.shift_l),
        ("Shift_R", &mut state.shift_r),
        ("Control_L", &mut state.control_l),
        ("Control_R", &mut state.control_r),
    ] {
        if let Some(s) =
            lookup_patch_path(patch, &["ascii_composer", "switch_key", key]).and_then(Value::as_str)
        {
            *target = s.to_string();
        }
    }

    if let Some(bindings_val) = lookup_patch_path(patch, &["key_binder", "bindings", "+"])
        && let Some(rules) = parse_key_bindings(bindings_val)
    {
        state.extra_bindings = rules;
    }
}

fn apply_switch_key_map(state: &mut RimeConfigState, sk: &Mapping) {
    for (key, target) in [
        ("Caps_Lock", &mut state.caps_lock),
        ("Shift_L", &mut state.shift_l),
        ("Shift_R", &mut state.shift_r),
        ("Control_L", &mut state.control_l),
        ("Control_R", &mut state.control_r),
    ] {
        if let Some(s) = sk
            .get(Value::String(key.to_string()))
            .and_then(Value::as_str)
        {
            *target = s.to_string();
        }
    }
}

fn parse_schema_list(val: &Value) -> Option<Vec<String>> {
    let seq = val.as_sequence()?;
    let mut ids = Vec::new();
    for item in seq {
        if let Some(id) = item.get("schema").and_then(Value::as_str) {
            ids.push(id.to_string());
        } else if let Some(id) = item.as_str() {
            ids.push(id.to_string());
        }
    }
    Some(ids)
}

fn parse_string_list(val: &Value) -> Option<Vec<String>> {
    let seq = val.as_sequence()?;
    let mut out = Vec::new();
    for item in seq {
        if let Some(s) = item.as_str() {
            out.push(s.to_string());
        }
    }
    Some(out)
}

fn parse_key_bindings(val: &Value) -> Option<Vec<KeyBindingRule>> {
    let seq = val.as_sequence()?;
    let mut out = Vec::new();
    for item in seq {
        let Some(m) = item.as_mapping() else {
            continue;
        };
        let when = m
            .get(Value::String("when".into()))
            .and_then(Value::as_str)
            .unwrap_or("has_menu")
            .to_string();
        let accept = m
            .get(Value::String("accept".into()))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if accept.is_empty() {
            continue;
        }
        let (action_kind, action_value) =
            if let Some(v) = m.get(Value::String("send".into())).and_then(Value::as_str) {
                ("send".to_string(), v.to_string())
            } else if let Some(v) = m
                .get(Value::String("toggle".into()))
                .and_then(Value::as_str)
            {
                ("toggle".to_string(), v.to_string())
            } else if let Some(v) = m
                .get(Value::String("select".into()))
                .and_then(Value::as_str)
            {
                ("select".to_string(), v.to_string())
            } else {
                continue;
            };
        out.push(KeyBindingRule {
            when,
            accept,
            action_kind,
            action_value,
        });
    }
    Some(out)
}

/// Loads effective frontend appearance & candidate bar settings for Weasel, Squirrel, and IBus.
/// Fcitx5 and Custom profiles return `supported = false` because Fcitx5 manages candidate layout in `classicui.conf`.
pub fn load_frontend_style(profile: &RimeProfile) -> FrontendStyleState {
    let (stem, is_weasel, uses_candidate_list_layout, supports_font_point, def_horz, def_font) =
        match profile.frontend {
            FrontendKind::Weasel => ("weasel", true, false, true, false, 14),
            FrontendKind::Squirrel => ("squirrel", false, true, true, false, 16),
            FrontendKind::IBus => ("ibus_rime", false, false, false, true, 14),
            FrontendKind::Fcitx5 | FrontendKind::Custom => return FrontendStyleState::default(),
        };

    let base_name = format!("{stem}.yaml");
    let custom_filename = format!("{stem}.custom.yaml");

    let mut layer_paths: Vec<(PathBuf, bool)> = Vec::new();
    for dir in profile.shared_dirs.iter().rev() {
        let p = dir.join(&base_name);
        if p.is_file() {
            layer_paths.push((p, false));
        }
    }
    let build_base = profile.user_dir.join("build").join(&base_name);
    if build_base.is_file() {
        layer_paths.push((build_base, false));
    }
    let user_base = profile.user_dir.join(&base_name);
    if user_base.is_file() {
        layer_paths.push((user_base, false));
    }
    let user_custom = profile.user_dir.join(&custom_filename);
    if user_custom.is_file() {
        layer_paths.push((user_custom, true));
    }

    let mut state = FrontendStyleState {
        supported: true,
        custom_filename,
        uses_candidate_list_layout,
        horizontal: def_horz,
        inline_preedit: true,
        color_scheme: String::new(),
        color_scheme_options: Vec::new(),
        supports_font_point,
        font_point: def_font,
        is_weasel,
        paging_on_scroll: true,
        display_tray_icon: false,
    };

    let mut scheme_map: Vec<(String, String)> = Vec::new();

    for (path, is_patch_file) in layer_paths {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(doc) = parse_rime_yaml_lenient(&raw) else {
            continue;
        };
        let Some(root) = doc.as_mapping() else {
            continue;
        };
        let layer_map = if is_patch_file {
            match root
                .get(Value::String("patch".into()))
                .and_then(Value::as_mapping)
            {
                Some(m) => m,
                None => continue,
            }
        } else {
            root
        };

        if let Some(schemes) =
            lookup_patch_path(layer_map, &["preset_color_schemes"]).and_then(Value::as_mapping)
        {
            for (k, v) in schemes {
                let Some(id) = k.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let name = v
                    .as_mapping()
                    .and_then(|m| m.get(Value::String("name".into())))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if let Some(existing) = scheme_map.iter_mut().find(|(eid, _)| eid == id) {
                    if !name.is_empty() {
                        existing.1 = name;
                    }
                } else {
                    scheme_map.push((id.to_string(), name));
                }
            }
        }

        if uses_candidate_list_layout {
            if let Some(layout) = lookup_patch_path(layer_map, &["style", "candidate_list_layout"])
                .and_then(Value::as_str)
            {
                match layout.trim() {
                    "linear" => state.horizontal = true,
                    "stacked" => state.horizontal = false,
                    _ => {}
                }
            } else if let Some(b) =
                lookup_patch_path(layer_map, &["style", "horizontal"]).and_then(Value::as_bool)
            {
                state.horizontal = b;
            }
        } else if let Some(b) =
            lookup_patch_path(layer_map, &["style", "horizontal"]).and_then(Value::as_bool)
        {
            state.horizontal = b;
        }

        if let Some(b) =
            lookup_patch_path(layer_map, &["style", "inline_preedit"]).and_then(Value::as_bool)
        {
            state.inline_preedit = b;
        }

        if let Some(val) = lookup_patch_path(layer_map, &["style", "color_scheme"]) {
            match val {
                Value::Null => state.color_scheme.clear(),
                Value::String(s) => {
                    let trimmed = s.trim();
                    state.color_scheme = if trimmed == "~" {
                        String::new()
                    } else {
                        trimmed.to_string()
                    };
                }
                _ => {}
            }
        }

        if supports_font_point
            && let Some(pt) =
                lookup_patch_path(layer_map, &["style", "font_point"]).and_then(Value::as_i64)
        {
            state.font_point = (pt as i32).clamp(6, 72);
        }

        if is_weasel {
            if let Some(b) = lookup_patch_path(layer_map, &["style", "paging_on_scroll"])
                .and_then(Value::as_bool)
            {
                state.paging_on_scroll = b;
            }
            if let Some(b) = lookup_patch_path(layer_map, &["style", "display_tray_icon"])
                .and_then(Value::as_bool)
            {
                state.display_tray_icon = b;
            }
        }
    }

    if matches!(profile.frontend, FrontendKind::IBus) {
        state.color_scheme_options = IBUS_COLOR_SCHEMES
            .iter()
            .map(|&(id, label)| ColorSchemeOption {
                id: id.to_string(),
                label_zh: label.to_string(),
            })
            .collect();
    } else {
        state.color_scheme_options = scheme_map
            .into_iter()
            .map(|(id, name)| ColorSchemeOption {
                label_zh: if name.is_empty() {
                    id.clone()
                } else {
                    format!("{name} ({id})")
                },
                id,
            })
            .collect();
    }

    if !state.color_scheme.is_empty()
        && !state
            .color_scheme_options
            .iter()
            .any(|opt| opt.id == state.color_scheme)
    {
        state.color_scheme_options.push(ColorSchemeOption {
            id: state.color_scheme.clone(),
            label_zh: format!("当前配色 ({})", state.color_scheme),
        });
    }

    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_switches_across_rime_ice_luna_and_wanxiang_with_precedence() {
        let tmp = std::env::temp_dir().join("rime_desktop_switches_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // 1. rime_ice style schema + user.yaml + custom.yaml override
        fs::write(
            tmp.join("rime_ice.schema.yaml"),
            r#"
schema:
  schema_id: rime_ice
switches:
  - name: ascii_mode
    states: [ 中, Ａ ]
  - name: ascii_punct
    states: [ ¥, $ ]
  - name: traditionalization
    states: [ 简, 繁 ]
  - name: emoji
    states: [ 💀, 😄 ]
    reset: 1
  - name: full_shape
    states: [ 半角, 全角 ]
  - name: search_single_char
    states: [ 正常, 单字 ]
"#,
        )
        .unwrap();
        fs::write(
            tmp.join("user.yaml"),
            r#"
var:
  option:
    ascii_punct: true
    traditionalization: true
"#,
        )
        .unwrap();
        fs::write(
            tmp.join("rime_ice.custom.yaml"),
            r#"
patch:
  switches/@2/reset: 0
  switches/@5/reset: 1
"#,
        )
        .unwrap();

        let sw = load_schema_switches(&tmp, &[], "rime_ice");
        assert!(sw.ascii_mode.supported && !sw.ascii_mode.enabled);
        assert!(sw.ascii_punct.supported && sw.ascii_punct.enabled); // from user.yaml
        assert!(sw.traditional.supported && !sw.traditional.enabled); // custom reset:0 overrides user.yaml
        assert!(sw.emoji.supported && sw.emoji.enabled); // schema reset:1
        assert!(sw.full_shape.supported && !sw.full_shape.enabled); // default 0
        assert!(sw.single_char.supported && sw.single_char.enabled); // custom reset:1

        // 2. luna_pinyin style: `simplification` has inverted polarity (reset:1 => Simplified => ui_enabled=false)
        fs::write(
            tmp.join("luna_pinyin_simp.schema.yaml"),
            r#"
schema:
  schema_id: luna_pinyin_simp
switches:
  - name: ascii_mode
    reset: 0
  - name: full_shape
  - name: zh_simp
    reset: 1
  - name: ascii_punct
"#,
        )
        .unwrap();
        let luna_sw = load_schema_switches(&tmp, &[], "luna_pinyin_simp");
        assert!(luna_sw.traditional.supported);
        assert!(!luna_sw.traditional.enabled); // zh_simp reset:1 => 简体
        assert!(!luna_sw.emoji.supported);
        assert!(!luna_sw.single_char.supported);
        let luna_binding = luna_sw.traditional.binding.as_ref().unwrap();
        assert_eq!(luna_binding.reset_value_for(true), 0); // 选繁体 => zh_simp reset:0
        assert_eq!(luna_binding.reset_value_for(false), 1); // 选简体 => zh_simp reset:1

        // 3. wanxiang style: `options: [s2s, s2t, s2hk, s2tw]` & `char_priority`
        fs::write(
            tmp.join("wanxiang.schema.yaml"),
            r#"
schema:
  schema_id: wanxiang
switches:
  - name: ascii_mode
  - options: [s2s, s2t, s2hk, s2tw]
    reset: 1
  - name: char_priority
    reset: 1
"#,
        )
        .unwrap();
        let wx_sw = load_schema_switches(&tmp, &[], "wanxiang");
        assert!(wx_sw.traditional.supported && wx_sw.traditional.enabled); // reset:1 => s2t => 繁体
        assert!(wx_sw.single_char.supported && wx_sw.single_char.enabled);
        let wx_binding = wx_sw.traditional.binding.as_ref().unwrap();
        assert_eq!(
            wx_binding.user_yaml_updates(false),
            vec![
                ("s2s".to_string(), true),
                ("s2t".to_string(), false),
                ("s2hk".to_string(), false),
                ("s2tw".to_string(), false),
            ]
        );

        // 4. Modern luna_pinyin v0.31 (`options: [zh_hant, zh_hans, zh_hant_hk, zh_hant_tw]`) + `__include` child (`luna_pinyin_simp`)
        fs::write(
            tmp.join("luna_pinyin.schema.yaml"),
            r#"
schema:
  schema_id: luna_pinyin
switches:
  - name: ascii_mode
    reset: 0
  - name: full_shape
  - options:
      - zh_hant
      - zh_hans
      - zh_hant_hk
      - zh_hant_tw
  - name: ascii_punct
"#,
        )
        .unwrap();
        fs::write(
            tmp.join("luna_pinyin_simp.schema.yaml"),
            r#"
__include: luna_pinyin.schema:/
__patch:
  - switches/@2/reset: 1
schema:
  schema_id: luna_pinyin_simp
"#,
        )
        .unwrap();

        let modern_luna = load_schema_switches(&tmp, &[], "luna_pinyin");
        assert!(modern_luna.traditional.supported);
        assert!(modern_luna.traditional.enabled); // index 0 = zh_hant => 繁体
        let modern_binding = modern_luna.traditional.binding.as_ref().unwrap();
        assert_eq!(modern_binding.reset_value_for(false), 1); // 简体 => zh_hans (index 1)
        assert_eq!(modern_binding.reset_value_for(true), 0); // 繁体 => zh_hant (index 0)
        assert_eq!(
            modern_binding.user_yaml_updates(false),
            vec![
                ("zh_hant".to_string(), false),
                ("zh_hans".to_string(), true),
                ("zh_hant_hk".to_string(), false),
                ("zh_hant_tw".to_string(), false),
            ]
        );

        let inherited_simp = load_schema_switches(&tmp, &[], "luna_pinyin_simp");
        assert!(inherited_simp.ascii_mode.supported);
        assert!(inherited_simp.full_shape.supported);
        assert!(inherited_simp.ascii_punct.supported);
        assert!(inherited_simp.traditional.supported && !inherited_simp.traditional.enabled); // __patch reset:1 => 简体

        // 5. t9 inheriting rime_ice via `__include: rime_ice.schema.yaml:/`
        fs::write(
            tmp.join("t9.schema.yaml"),
            r#"
__include: rime_ice.schema.yaml:/
schema:
  schema_id: t9
"#,
        )
        .unwrap();
        let t9_sw = load_schema_switches(&tmp, &[], "t9");
        assert!(t9_sw.emoji.supported && t9_sw.single_char.supported);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn loads_weasel_squirrel_ibus_and_fcitx5_frontend_styles() {
        let tmp = std::env::temp_dir().join("rime_desktop_frontend_style_test");
        let _ = fs::remove_dir_all(&tmp);
        let shared = tmp.join("shared");
        let user = tmp.join("user");
        fs::create_dir_all(&shared).unwrap();
        fs::create_dir_all(&user).unwrap();

        fs::write(
            shared.join("weasel.yaml"),
            r#"style:
  color_scheme: aqua
  font_point: 14
  inline_preedit: true
  horizontal: false
  paging_on_scroll: true
  display_tray_icon: false
preset_color_schemes:
  aqua:
    name: "碧水／Aqua"
  nord:
    name: "远山／Nord"
"#,
        )
        .unwrap();

        let weasel_prof = RimeProfile {
            frontend: FrontendKind::Weasel,
            label: "小狼毫".into(),
            user_dir: user.clone(),
            shared_dirs: vec![shared.clone()],
            exists: true,
        };
        let initial = load_frontend_style(&weasel_prof);
        assert!(initial.supported);
        assert!(!initial.horizontal);
        assert_eq!(initial.font_point, 14);
        assert_eq!(initial.color_scheme, "aqua");
        assert_eq!(initial.color_scheme_options.len(), 2);

        fs::write(
            user.join("weasel.custom.yaml"),
            "patch:\n  \"style/horizontal\": true\n  style/font_point: 16\n  style/color_scheme: nord\n",
        )
        .unwrap();
        let patched = load_frontend_style(&weasel_prof);
        assert!(patched.horizontal);
        assert_eq!(patched.font_point, 16);
        assert_eq!(patched.color_scheme, "nord");

        fs::write(
            shared.join("squirrel.yaml"),
            "style:\n  candidate_list_layout: linear\n  font_point: 18\n",
        )
        .unwrap();
        let squirrel_prof = RimeProfile {
            frontend: FrontendKind::Squirrel,
            label: "鼠须管".into(),
            user_dir: user.clone(),
            shared_dirs: vec![shared.clone()],
            exists: true,
        };
        let squirrel = load_frontend_style(&squirrel_prof);
        assert!(squirrel.supported);
        assert!(squirrel.uses_candidate_list_layout);
        assert!(squirrel.horizontal);
        assert_eq!(squirrel.font_point, 18);

        let ibus_prof = RimeProfile {
            frontend: FrontendKind::IBus,
            label: "IBus".into(),
            user_dir: user.clone(),
            shared_dirs: vec![shared.clone()],
            exists: true,
        };
        let ibus = load_frontend_style(&ibus_prof);
        assert!(ibus.supported);
        assert!(!ibus.supports_font_point);
        assert_eq!(ibus.color_scheme_options.len(), 5);

        let fcitx_prof = RimeProfile {
            frontend: FrontendKind::Fcitx5,
            label: "Fcitx5".into(),
            user_dir: user.clone(),
            shared_dirs: vec![shared],
            exists: true,
        };
        assert!(!load_frontend_style(&fcitx_prof).supported);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn loads_schema_settings_from_tab_containing_schema_yaml() {
        let tmp = std::env::temp_dir().join("rime_desktop_tab_schema_settings_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        fs::write(
            tmp.join("rime_ice.schema.yaml"),
            "schema:\n  schema_id: rime_ice\nswitches:\n  - name: ascii_mode\n    reset: 0\ntranslator:\n  spelling_hints: 0\n  always_show_comments: false\npin_cand_filter:\n  - d\t的\n",
        )
        .unwrap();

        let settings = load_schema_settings(&tmp, &[], "rime_ice");
        assert!(!settings.show_spelling_hints);
        assert!(settings.switches.ascii_mode.supported);
        assert!(!settings.switches.ascii_mode.enabled);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn option_spec_tables_are_non_empty_with_unique_codes() {
        use std::collections::HashSet;
        for specs in [
            ASCII_SWITCH_OPTION_SPECS,
            CAPS_LOCK_OPTION_SPECS,
            KEY_BINDER_WHEN_SPECS,
            KEY_BINDER_ACTION_KIND_SPECS,
            IBUS_COLOR_SCHEMES,
            MIRROR_PRESET_SPECS,
        ] {
            assert!(!specs.is_empty());
            let mut seen = HashSet::new();
            for &(code, label) in specs {
                assert!(!label.is_empty());
                assert!(seen.insert(code), "duplicate code: {code}");
            }
        }
    }
}
