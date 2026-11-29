use serde_yaml_ng::{Mapping, Value};
use std::fs;
use std::path::{Path, PathBuf};

pub const ASCII_SWITCH_ACTIONS: &[&str] = &[
    "commit_code",
    "commit_text",
    "inline_ascii",
    "clear",
    "noop",
    "set_ascii_mode",
    "unset_ascii_mode",
];

pub const CAPS_LOCK_ACTIONS: &[&str] = &["clear", "commit_code", "commit_text", "noop"];

pub const KEY_BINDER_WHEN: &[&str] = &["has_menu", "composing", "paging", "always"];

pub const KEY_BINDER_ACTION_KINDS: &[&str] = &["send", "toggle", "select"];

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

pub const SELECT_TARGETS: &[(&str, &str)] = &[
    (".next", "下一个方案"),
    (".prev", "上一个方案"),
];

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

/// Loads effective static Rime configuration by layering `default.custom.yaml`'s `patch:`
/// on top of `default.yaml`, plus active schema's spelling-hint setting.
pub fn load_effective_config(user_dir: &Path, shared_dirs: &[PathBuf]) -> RimeConfigState {
    let mut state = RimeConfigState::default();

    if let Some(default_val) = read_default_yaml(user_dir, shared_dirs) {
        apply_base_default(&mut state, &default_val);
    }

    let custom_path = user_dir.join("default.custom.yaml");
    if let Ok(raw) = fs::read_to_string(&custom_path) {
        if let Ok(custom_val) = serde_yaml_ng::from_str::<Value>(&raw) {
            if let Some(patch) = custom_val.get("patch").and_then(Value::as_mapping) {
                apply_patch(&mut state, patch);
            }
        }
    }

    if let Some(prev) = read_previously_selected_schema(user_dir) {
        state.active_schema = prev;
    } else if let Some(first) = state.schema_list.first() {
        state.active_schema = first.clone();
    }

    if !state.active_schema.is_empty() {
        state.show_spelling_hints =
            load_spelling_hints(user_dir, shared_dirs, &state.active_schema);
    }

    state.page_size = state.page_size.clamp(1, 10);
    state
}

/// Reads effective candidate spelling-hint setting (`translator/spelling_hints` &
/// `translator/always_show_comments`) for a specific schema.
pub fn load_spelling_hints(user_dir: &Path, shared_dirs: &[PathBuf], schema_id: &str) -> bool {
    let mut show_hints = true;

    if let Some(schema_doc) = read_schema_yaml(user_dir, shared_dirs, schema_id) {
        if let Some(translator) = schema_doc.get("translator").and_then(Value::as_mapping) {
            if let Some(hints) = translator
                .get(Value::String("spelling_hints".into()))
                .and_then(Value::as_i64)
            {
                show_hints = hints > 0;
            }
            if let Some(always) = translator
                .get(Value::String("always_show_comments".into()))
                .and_then(Value::as_bool)
            {
                if !always {
                    show_hints = false;
                }
            }
        }
    }

    let custom_path = user_dir.join(format!("{schema_id}.custom.yaml"));
    if let Ok(raw) = fs::read_to_string(&custom_path) {
        if let Ok(doc) = serde_yaml_ng::from_str::<Value>(&raw) {
            if let Some(patch) = doc.get("patch").and_then(Value::as_mapping) {
                if let Some(hints) = lookup_patch_path(patch, &["translator", "spelling_hints"])
                    .and_then(Value::as_i64)
                {
                    show_hints = hints > 0;
                }
                if let Some(always) =
                    lookup_patch_path(patch, &["translator", "always_show_comments"])
                        .and_then(Value::as_bool)
                {
                    if !always {
                        show_hints = false;
                    }
                }
            }
        }
    }

    show_hints
}

fn read_schema_yaml(user_dir: &Path, shared_dirs: &[PathBuf], schema_id: &str) -> Option<Value> {
    let fname = format!("{schema_id}.schema.yaml");
    let user_p = user_dir.join(&fname);
    if let Ok(raw) = fs::read_to_string(&user_p) {
        if let Ok(val) = serde_yaml_ng::from_str::<Value>(&raw) {
            return Some(val);
        }
    }
    for shared in shared_dirs {
        let p = shared.join(&fname);
        if let Ok(raw) = fs::read_to_string(&p) {
            if let Ok(val) = serde_yaml_ng::from_str::<Value>(&raw) {
                return Some(val);
            }
        }
    }
    None
}

fn read_previously_selected_schema(user_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(user_dir.join("user.yaml")).ok()?;
    let doc: Value = serde_yaml_ng::from_str(&raw).ok()?;
    doc.get("var")?
        .get("previously_selected_schema")?
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_default_yaml(user_dir: &Path, shared_dirs: &[PathBuf]) -> Option<Value> {
    let user_default = user_dir.join("default.yaml");
    if let Ok(raw) = fs::read_to_string(&user_default) {
        if let Ok(val) = serde_yaml_ng::from_str::<Value>(&raw) {
            return Some(val);
        }
    }
    for shared in shared_dirs {
        let p = shared.join("default.yaml");
        if let Ok(raw) = fs::read_to_string(&p) {
            if let Ok(val) = serde_yaml_ng::from_str::<Value>(&raw) {
                return Some(val);
            }
        }
    }
    None
}

fn apply_base_default(state: &mut RimeConfigState, doc: &Value) {
    if let Some(list) = doc.get("schema_list").and_then(parse_schema_list) {
        if !list.is_empty() {
            state.schema_list = list;
        }
    }
    if let Some(n) = doc
        .get("menu")
        .and_then(|m| m.get("page_size"))
        .and_then(Value::as_i64)
    {
        state.page_size = n as i32;
    }
    if let Some(switcher) = doc.get("switcher") {
        if let Some(keys) = switcher.get("hotkeys").and_then(parse_string_list) {
            state.switcher_hotkeys = keys;
        }
    }
    if let Some(punct) = doc.get("punctuator") {
        if let Some(action) = punct
            .get("digit_separator_action")
            .and_then(Value::as_str)
        {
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
    if let Some(list) = lookup_patch_path(patch, &["schema_list"]).and_then(parse_schema_list) {
        if !list.is_empty() {
            state.schema_list = list;
        }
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

    if let Some(b) = lookup_patch_path(patch, &["ascii_composer", "good_old_caps_lock"])
        .and_then(Value::as_bool)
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
        if let Some(s) = lookup_patch_path(patch, &["ascii_composer", "switch_key", key])
            .and_then(Value::as_str)
        {
            *target = s.to_string();
        }
    }

    if let Some(bindings_val) = lookup_patch_path(patch, &["key_binder", "bindings", "+"]) {
        if let Some(rules) = parse_key_bindings(bindings_val) {
            state.extra_bindings = rules;
        }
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
        if let Some(s) = sk.get(Value::String(key.to_string())).and_then(Value::as_str) {
            *target = s.to_string();
        }
    }
}

pub fn lookup_patch_path<'a>(map: &'a Mapping, segments: &[&str]) -> Option<&'a Value> {
    if segments.is_empty() {
        return None;
    }
    let joined = segments.join("/");
    if let Some(v) = map.get(Value::String(joined)) {
        return Some(v);
    }
    for split in (1..segments.len()).rev() {
        let prefix = segments[..split].join("/");
        if let Some(sub) = map.get(Value::String(prefix)).and_then(Value::as_mapping) {
            if let Some(v) = lookup_patch_path(sub, &segments[split..]) {
                return Some(v);
            }
        }
    }
    None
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
        let (action_kind, action_value) = if let Some(v) =
            m.get(Value::String("send".into())).and_then(Value::as_str)
        {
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
