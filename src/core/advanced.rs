use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml_ng::{Mapping, Number, Value};

use crate::core::patch::save_yaml_with_backup;
use crate::core::schema::SchemaEntry;
use crate::platform::{FrontendKind, RimeProfile};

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

/// Maximum number of entries in a mapping to flatten recursively instead of folding as a flow map.
const MAX_FLATTEN_MAP_LEN: usize = 16;
const MAX_FLATTEN_DEPTH: usize = 4;

/// Map prefixes that contain large lookup tables or dense binding rules and should stay folded.
const FOLDED_TABLE_KEYS: &[&str] = &[
    "punctuator/half_shape",
    "punctuator/full_shape",
    "punctuator/symbols",
    "preset_color_schemes",
    "navigator/bindings",
    "editor/bindings",
    "key_binder/bindings",
    "var/schema_access_time",
];

fn is_folded_table_key(path: &str) -> bool {
    FOLDED_TABLE_KEYS
        .iter()
        .any(|prefix| path == *prefix || path.starts_with(&format!("{prefix}/")))
}

/// Resolves the readable path for `filename` (`user_dir` first, then `shared_dirs`, then `user_dir/build`).
fn resolve_readable_file(profile: &RimeProfile, filename: &str) -> Option<(PathBuf, bool)> {
    let user_candidate = profile.user_dir.join(filename);
    if user_candidate.is_file() {
        let is_preset = !filename.ends_with(".custom.yaml")
            && filename != "user.yaml"
            && filename != "installation.yaml"
            && profile
                .shared_dirs
                .iter()
                .any(|d| d.join(filename).is_file());
        return Some((user_candidate, is_preset));
    }
    for dir in &profile.shared_dirs {
        let candidate = dir.join(filename);
        if candidate.is_file() {
            return Some((candidate, true));
        }
    }
    let build_candidate = profile.user_dir.join("build").join(filename);
    if build_candidate.is_file() {
        return Some((build_candidate, true));
    }
    None
}

fn push_discovered_file(
    out: &mut Vec<AdvancedFileEntry>,
    seen: &mut HashSet<String>,
    profile: &RimeProfile,
    filename: String,
    label_prefix: &str,
    save_target: AdvancedSaveTarget,
    include_if_missing: bool,
) {
    if !seen.insert(filename.clone()) {
        return;
    }

    let resolved = resolve_readable_file(profile, &filename);
    if resolved.is_none() && !include_if_missing {
        return;
    }

    let (source_path, is_shared_preset) = match resolved {
        Some((p, preset)) => (Some(p), preset),
        None => (None, false),
    };

    let patch_target_filename = match &save_target {
        AdvancedSaveTarget::DirectPatchFile(name)
        | AdvancedSaveTarget::DirectPlainFile(name)
        | AdvancedSaveTarget::RouteToCustomPatch(name) => name.clone(),
    };

    let open_path = match &save_target {
        AdvancedSaveTarget::DirectPatchFile(name) | AdvancedSaveTarget::DirectPlainFile(name) => {
            let user_path = profile.user_dir.join(name);
            if user_path.is_file() {
                user_path
            } else {
                source_path.clone().unwrap_or(user_path)
            }
        }
        AdvancedSaveTarget::RouteToCustomPatch(_) => source_path
            .clone()
            .unwrap_or_else(|| profile.user_dir.join(&filename)),
    };

    let exists_on_disk = source_path.is_some();
    let display_label = format!("{label_prefix} ({filename})");

    out.push(AdvancedFileEntry {
        id: filename.clone(),
        filename,
        display_label,
        source_path,
        open_path,
        save_target,
        exists_on_disk,
        is_shared_preset,
        patch_target_filename,
    });
}

fn frontend_config_candidates(frontend: &FrontendKind) -> Vec<(&'static str, &'static str)> {
    match frontend {
        FrontendKind::Fcitx5 => vec![("fcitx5.yaml", "Fcitx5 前端配置")],
        FrontendKind::IBus => vec![("ibus_rime.yaml", "IBus 前端配置")],
        FrontendKind::Squirrel => vec![("squirrel.yaml", "鼠须管前端配置")],
        FrontendKind::Weasel => vec![("weasel.yaml", "小狼毫前端配置")],
        FrontendKind::Custom => vec![
            ("fcitx5.yaml", "Fcitx5 前端配置"),
            ("ibus_rime.yaml", "IBus 前端配置"),
            ("squirrel.yaml", "鼠须管前端配置"),
            ("weasel.yaml", "小狼毫前端配置"),
        ],
    }
}

/// Discovers all editable YAML files relevant to `active_schema`, frontend, and user state.
pub fn discover_advanced_files(
    profile: &RimeProfile,
    active_schema: &str,
) -> Vec<AdvancedFileEntry> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let schema = active_schema.trim();

    if !schema.is_empty() {
        let custom_name = format!("{schema}.custom.yaml");
        push_discovered_file(
            &mut out,
            &mut seen,
            profile,
            custom_name.clone(),
            "当前方案补丁",
            AdvancedSaveTarget::DirectPatchFile(custom_name),
            true,
        );
    }

    push_discovered_file(
        &mut out,
        &mut seen,
        profile,
        "default.custom.yaml".to_string(),
        "全局默认补丁",
        AdvancedSaveTarget::DirectPatchFile("default.custom.yaml".to_string()),
        true,
    );

    let mut schema_deps = Vec::new();
    if !schema.is_empty() {
        let schema_filename = format!("{schema}.schema.yaml");
        if let Some((path, _)) = resolve_readable_file(profile, &schema_filename) {
            schema_deps = extract_schema_dependencies(&path);
        }
        let target_custom = format!("{schema}.custom.yaml");
        push_discovered_file(
            &mut out,
            &mut seen,
            profile,
            schema_filename,
            "当前方案定义",
            AdvancedSaveTarget::RouteToCustomPatch(target_custom),
            false,
        );
    }

    push_discovered_file(
        &mut out,
        &mut seen,
        profile,
        "default.yaml".to_string(),
        "全局默认预设",
        AdvancedSaveTarget::RouteToCustomPatch("default.custom.yaml".to_string()),
        false,
    );

    for dep in schema_deps {
        if dep.is_empty() || dep == schema {
            continue;
        }
        let dep_custom = format!("{dep}.custom.yaml");
        push_discovered_file(
            &mut out,
            &mut seen,
            profile,
            dep_custom.clone(),
            &format!("依赖方案补丁 · {dep}"),
            AdvancedSaveTarget::DirectPatchFile(dep_custom.clone()),
            false,
        );
        let dep_schema = format!("{dep}.schema.yaml");
        push_discovered_file(
            &mut out,
            &mut seen,
            profile,
            dep_schema,
            &format!("依赖方案定义 · {dep}"),
            AdvancedSaveTarget::RouteToCustomPatch(dep_custom),
            false,
        );
    }

    let include_frontend_custom = profile.frontend != FrontendKind::Custom;
    for (cfg_name, label) in frontend_config_candidates(&profile.frontend) {
        let stem = cfg_name.trim_end_matches(".yaml");
        let custom_name = format!("{stem}.custom.yaml");
        push_discovered_file(
            &mut out,
            &mut seen,
            profile,
            custom_name.clone(),
            &format!("{label}补丁"),
            AdvancedSaveTarget::DirectPatchFile(custom_name.clone()),
            include_frontend_custom,
        );
        push_discovered_file(
            &mut out,
            &mut seen,
            profile,
            cfg_name.to_string(),
            label,
            AdvancedSaveTarget::RouteToCustomPatch(custom_name),
            false,
        );
    }

    for (sys_name, label) in [
        ("user.yaml", "用户运行时状态"),
        ("installation.yaml", "安装与同步信息"),
    ] {
        push_discovered_file(
            &mut out,
            &mut seen,
            profile,
            sys_name.to_string(),
            label,
            AdvancedSaveTarget::DirectPlainFile(sys_name.to_string()),
            false,
        );
    }

    out
}

fn extract_schema_dependencies(schema_path: &Path) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(schema_path) else {
        return Vec::new();
    };
    let Ok(Value::Mapping(root)) = parse_rime_yaml_lenient(&raw) else {
        return Vec::new();
    };
    let Some(Value::Mapping(schema_map)) = root.get(Value::String("schema".to_string())) else {
        return Vec::new();
    };
    let Some(Value::Sequence(deps)) = schema_map.get(Value::String("dependencies".to_string()))
    else {
        return Vec::new();
    };
    deps.iter()
        .filter_map(|v| v.as_str().map(str::trim).map(str::to_string))
        .filter(|s| !s.is_empty())
        .collect()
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
        if body.contains('\t') {
            if let Some(fixed) = rewrite_tabbed_scalar_line(body) {
                out.push_str(&fixed);
                if has_nl {
                    out.push('\n');
                }
                continue;
            }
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

/// Context extracted from sibling Rime configs to populate dynamic dropdowns (schemes, switches, OpenCC).
struct FieldContext {
    switch_states: HashMap<usize, Vec<String>>,
    color_schemes: Vec<(String, String)>,
    is_ibus_file: bool,
    opencc_files: Vec<String>,
    schemas: Vec<(String, String)>,
}

fn parse_yaml_doc_with_fallback(path: &Path, filename: &str) -> Result<Value, String> {
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("读取 {} 失败：{err}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Value::Null);
    }
    match parse_rime_yaml_lenient(&raw) {
        Ok(v) => Ok(v),
        Err(first_err) => {
            if let Some(build_fallback) = find_build_fallback_path(path, filename) {
                let build_raw = fs::read_to_string(&build_fallback).map_err(|err| {
                    format!("读取编译回退文件 {} 失败：{err}", build_fallback.display())
                })?;
                parse_rime_yaml_lenient(&build_raw).map_err(|err| {
                    format!(
                        "解析 {} 失败：{first_err}；回退文件也失败：{err}",
                        path.display()
                    )
                })
            } else {
                Err(format!("解析 {} 失败：{first_err}", path.display()))
            }
        }
    }
}

fn build_field_context(
    profile: &RimeProfile,
    entry: &AdvancedFileEntry,
    doc: &Value,
    discovered_schemas: &[SchemaEntry],
) -> FieldContext {
    let mut switch_states = extract_switch_states(doc);
    let mut color_schemes = extract_color_schemes(doc);

    if let Some(stem) = entry.filename.strip_suffix(".custom.yaml") {
        if switch_states.is_empty() {
            let sibling_schema = format!("{stem}.schema.yaml");
            if let Some((path, _)) = resolve_readable_file(profile, &sibling_schema) {
                if let Ok(sib_doc) = parse_yaml_doc_with_fallback(&path, &sibling_schema) {
                    switch_states = extract_switch_states(&sib_doc);
                }
            }
        }
        if color_schemes.is_empty() {
            let sibling_cfg = format!("{stem}.yaml");
            if let Some((path, _)) = resolve_readable_file(profile, &sibling_cfg) {
                if let Ok(sib_doc) = parse_yaml_doc_with_fallback(&path, &sibling_cfg) {
                    color_schemes = extract_color_schemes(&sib_doc);
                }
            }
        }
    }

    let opencc_files = scan_opencc_json_files(profile);
    let schemas = discovered_schemas
        .iter()
        .map(|s| (s.schema_id.clone(), s.display_name.clone()))
        .collect();

    let is_ibus_file =
        entry.filename == "ibus_rime.yaml" || entry.filename == "ibus_rime.custom.yaml";

    FieldContext {
        switch_states,
        color_schemes,
        is_ibus_file,
        opencc_files,
        schemas,
    }
}

fn extract_switch_states(doc: &Value) -> HashMap<usize, Vec<String>> {
    let mut out = HashMap::new();
    let Some(root_map) = doc.as_mapping() else {
        return out;
    };
    let Some(Value::Sequence(seq)) = root_map.get(Value::String("switches".to_string())) else {
        return out;
    };

    for (idx, item) in seq.iter().enumerate() {
        let Some(m) = item.as_mapping() else {
            continue;
        };
        let labels_val = m
            .get(Value::String("states".to_string()))
            .or_else(|| m.get(Value::String("options".to_string())));
        let Some(Value::Sequence(labels_seq)) = labels_val else {
            continue;
        };
        let labels: Vec<String> = labels_seq
            .iter()
            .map(|v| match v {
                Value::String(s) => s.clone(),
                other => format_flow_yaml(other),
            })
            .collect();
        if !labels.is_empty() {
            out.insert(idx, labels);
        }
    }
    out
}

fn extract_color_schemes(doc: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(root_map) = doc.as_mapping() else {
        return out;
    };
    let Some(Value::Mapping(schemes)) =
        root_map.get(Value::String("preset_color_schemes".to_string()))
    else {
        return out;
    };
    for (k, v) in schemes {
        let id = yaml_key_to_string(k);
        if id.is_empty() {
            continue;
        }
        let name = v
            .as_mapping()
            .and_then(|m| m.get(Value::String("name".to_string())))
            .and_then(|n| n.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        out.push((id, name));
    }
    out
}

fn scan_opencc_json_files(profile: &RimeProfile) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    let mut dirs = Vec::with_capacity(1 + profile.shared_dirs.len());
    dirs.push(profile.user_dir.join("opencc"));
    for d in &profile.shared_dirs {
        dirs.push(d.join("opencc"));
    }

    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for item in entries.flatten() {
            let path = item.path();
            if !path.is_file() {
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if seen.insert(name.to_string()) {
                        out.push(name.to_string());
                    }
                }
            }
        }
    }
    out.sort();
    out
}

/// Loads all editable fields from the specified `AdvancedFileEntry` with context-aware controls.
pub fn load_advanced_fields(
    profile: &RimeProfile,
    entry: &AdvancedFileEntry,
    discovered_schemas: &[SchemaEntry],
) -> Result<Vec<AdvancedFieldItem>, String> {
    let Some(path) = &entry.source_path else {
        return Ok(Vec::new());
    };
    if !path.is_file() {
        return Ok(Vec::new());
    }

    let doc = parse_yaml_doc_with_fallback(path, &entry.filename)?;
    if doc.is_null() {
        return Ok(Vec::new());
    }

    let ctx = build_field_context(profile, entry, &doc, discovered_schemas);

    let root_value = match &entry.save_target {
        AdvancedSaveTarget::DirectPatchFile(_) => {
            if let Value::Mapping(ref map) = doc {
                if let Some(patch_val) = map.get(Value::String("patch".to_string())) {
                    patch_val
                } else {
                    &doc
                }
            } else {
                &doc
            }
        }
        _ => &doc,
    };

    let mut raw_fields: Vec<(String, Value)> = Vec::new();
    flatten_yaml_value("", root_value, 0, &mut raw_fields);

    let mut items = Vec::with_capacity(raw_fields.len());
    let mut used_labels: HashSet<String> = HashSet::new();

    for (yaml_key, raw_val) in raw_fields {
        let base_label = yaml_key_to_zh_label(&yaml_key);
        let unique_label = make_unique_zh_label(&base_label, &yaml_key, &mut used_labels);
        let section_zh = section_zh_for_key(&yaml_key);
        let control = build_field_control(&yaml_key, &raw_val, &ctx);
        items.push(AdvancedFieldItem {
            yaml_key,
            label_zh: unique_label,
            section_zh,
            control,
        });
    }

    Ok(items)
}

fn find_build_fallback_path(source_path: &Path, filename: &str) -> Option<PathBuf> {
    let parent = source_path.parent()?;
    let candidate = parent.join("build").join(filename);
    if candidate.is_file() && candidate != source_path {
        Some(candidate)
    } else {
        None
    }
}

fn flatten_yaml_value(prefix: &str, val: &Value, depth: usize, out: &mut Vec<(String, Value)>) {
    match val {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Tagged(_) => {
            if !prefix.is_empty() {
                out.push((prefix.to_string(), val.clone()));
            }
        }
        Value::Sequence(seq) => {
            let should_expand_switches = !prefix.is_empty()
                && (prefix == "switches" || prefix.ends_with("/switches"))
                && !seq.is_empty()
                && seq.len() <= MAX_FLATTEN_MAP_LEN
                && depth < MAX_FLATTEN_DEPTH
                && seq.iter().all(|item| matches!(item, Value::Mapping(_)));

            if should_expand_switches {
                for (idx, item) in seq.iter().enumerate() {
                    let item_prefix = format!("{prefix}/@{idx}");
                    flatten_yaml_value(&item_prefix, item, depth + 1, out);
                }
            } else if !prefix.is_empty() {
                out.push((prefix.to_string(), val.clone()));
            }
        }
        Value::Mapping(map) => {
            if map.is_empty() {
                if !prefix.is_empty() {
                    out.push((prefix.to_string(), val.clone()));
                }
                return;
            }
            let expand = prefix.is_empty()
                || (depth < MAX_FLATTEN_DEPTH
                    && map.len() <= MAX_FLATTEN_MAP_LEN
                    && !is_folded_table_key(prefix));
            if expand {
                for (k, v) in map {
                    let key_str = yaml_key_to_string(k);
                    if key_str == "__build_info" {
                        continue;
                    }
                    let child_path = if prefix.is_empty() {
                        key_str
                    } else {
                        format!("{prefix}/{key_str}")
                    };
                    flatten_yaml_value(&child_path, v, depth + 1, out);
                }
            } else {
                out.push((prefix.to_string(), val.clone()));
            }
        }
    }
}

fn yaml_key_to_string(k: &Value) -> String {
    match k {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_string(),
        other => format_flow_yaml(other),
    }
}

fn str_options(pairs: &[(&str, &str)]) -> Vec<FieldOption> {
    pairs
        .iter()
        .map(|(code, label)| FieldOption {
            value: Value::String((*code).to_string()),
            label_zh: (*label).to_string(),
        })
        .collect()
}

fn make_choice_control(
    mut options: Vec<FieldOption>,
    current_val: &Value,
    prefer_radio_for_two: bool,
) -> FieldControl {
    let idx = if let Some(found) = options.iter().position(|opt| opt.value == *current_val) {
        found
    } else {
        options.push(FieldOption {
            value: current_val.clone(),
            label_zh: format!("当前自定义值 ({})", format_flow_yaml(current_val)),
        });
        options.len() - 1
    };

    if prefer_radio_for_two && options.len() == 2 {
        let mut iter = options.into_iter();
        let opt_a = iter.next().unwrap();
        let opt_b = iter.next().unwrap();
        FieldControl::Radio {
            options: [opt_a, opt_b],
            selected_b: idx == 1,
        }
    } else {
        FieldControl::Select {
            options,
            selected_index: idx,
        }
    }
}

fn parse_switch_reset_index(yaml_key: &str) -> Option<usize> {
    let rest = yaml_key.strip_prefix("switches/@")?;
    let idx_str = rest.strip_suffix("/reset")?;
    idx_str.parse::<usize>().ok()
}

fn bool_labels_for_key(yaml_key: &str) -> (&'static str, &'static str) {
    match yaml_key {
        "style/horizontal" => ("横向排列", "纵向排列"),
        "style/inline_preedit" => ("行内嵌入", "独立候选框"),
        "switcher/fold_options" => ("折叠显示", "展开显示"),
        "style/paging_on_scroll" => ("滚动翻页", "滚动选词"),
        "ascii_composer/good_old_caps_lock" => ("开启（按传统锁定大写）", "关闭（自动切回中文）"),
        "var/option/ascii_mode" => ("英文模式", "中文模式"),
        "var/option/ascii_punct" => ("英文标点", "中文标点"),
        "var/option/full_shape" => ("全角字符", "半角字符"),
        "var/option/traditionalization" => ("繁体中文", "简体中文"),
        "var/option/simplification" => ("简体中文", "繁体中文"),
        "var/option/single_char" | "var/option/search_single_char" => ("仅单字", "正常词组"),
        _ => ("开启", "关闭"),
    }
}

fn int_bounds_for_key(yaml_key: &str) -> Option<(i32, i32)> {
    Some(match yaml_key {
        "menu/page_size" => (1, 10),
        "translator/spelling_hints" | "translator/max_phrase_length" | "speller/max_code_length" => {
            (0, 20)
        }
        "style/font_point" | "style/label_font_point" | "style/comment_font_point" => (6, 72),
        "long_word_filter/count" | "long_word_filter/idx" | "reduce_english_filter/idx" => {
            (0, 50)
        }
        "show_notifications_time" => (0, 10000),
        "style/candidate_abbreviate_length" => (0, 200),
        _ => return None,
    })
}

fn opencc_options(discovered: &[String]) -> Vec<FieldOption> {
    let builtin: &[(&str, &str)] = &[
        ("s2t.json", "简转繁标准 (s2t.json)"),
        ("s2tw.json", "简转台湾正体 (s2tw.json)"),
        ("s2twp.json", "简转台湾正体含惯用词 (s2twp.json)"),
        ("s2hk.json", "简转香港繁体 (s2hk.json)"),
        ("t2s.json", "繁转简标准 (t2s.json)"),
        ("tw2s.json", "台湾正体转简 (tw2s.json)"),
        ("tw2sp.json", "台湾正体转简含惯用词 (tw2sp.json)"),
        ("hk2s.json", "香港繁体转简 (hk2s.json)"),
        ("emoji.json", "表情符号映射 (emoji.json)"),
    ];
    let mut seen: HashSet<String> = HashSet::new();
    let mut opts = Vec::new();
    for (file, label) in builtin {
        seen.insert((*file).to_string());
        opts.push(FieldOption {
            value: Value::String((*file).to_string()),
            label_zh: (*label).to_string(),
        });
    }
    for file in discovered {
        if seen.insert(file.clone()) {
            opts.push(FieldOption {
                value: Value::String(file.clone()),
                label_zh: format!("本地配置 ({file})"),
            });
        }
    }
    opts
}

fn build_field_control(yaml_key: &str, val: &Value, ctx: &FieldContext) -> FieldControl {
    // 1. Official Rime multi-option & documented enum keys (checked before generic bool/int/text).
    if yaml_key == "ascii_composer/switch_key/Caps_Lock" {
        return make_choice_control(
            str_options(&[
                ("clear", "清除编码并切英文 (clear)"),
                ("commit_code", "提交编码并切英文 (commit_code)"),
                ("commit_text", "提交候选词并切英文 (commit_text)"),
                ("noop", "不处理 (noop)"),
            ]),
            val,
            false,
        );
    }

    if matches!(
        yaml_key,
        "ascii_composer/switch_key/Shift_L"
            | "ascii_composer/switch_key/Shift_R"
            | "ascii_composer/switch_key/Control_L"
            | "ascii_composer/switch_key/Control_R"
            | "ascii_composer/switch_key/Eisu_toggle"
    ) {
        return make_choice_control(
            str_options(&[
                ("commit_code", "提交编码并切英文 (commit_code)"),
                ("commit_text", "提交候选词并切英文 (commit_text)"),
                ("inline_ascii", "临时英文模式 (inline_ascii)"),
                ("clear", "清除编码并切英文 (clear)"),
                ("noop", "不处理 (noop)"),
                ("set_ascii_mode", "切换到英文模式 (set_ascii_mode)"),
                ("unset_ascii_mode", "切换到中文模式 (unset_ascii_mode)"),
            ]),
            val,
            false,
        );
    }

    if yaml_key == "show_notifications" {
        let opts = vec![
            FieldOption {
                value: Value::Bool(true),
                label_zh: "全部状态变化通知 (true)".to_string(),
            },
            FieldOption {
                value: Value::Bool(false),
                label_zh: "关闭状态通知 (false)".to_string(),
            },
            FieldOption {
                value: Value::String("option_list".to_string()),
                label_zh: "仅方案开头选项通知 (option_list)".to_string(),
            },
        ];
        return make_choice_control(opts, val, false);
    }

    if yaml_key == "show_notifications_when" {
        return make_choice_control(
            str_options(&[
                ("appropriate", "适时通知 (appropriate)"),
                ("always", "总是通知 (always)"),
                ("never", "从不通知 (never)"),
            ]),
            val,
            false,
        );
    }

    if yaml_key == "keyboard_layout" {
        return make_choice_control(
            str_options(&[
                ("last", "沿用上次英文键盘布局 (last)"),
                ("default", "强制美式键盘 US/ABC (default)"),
                ("_custom_", "自定义键盘布局 (_custom_)"),
            ]),
            val,
            false,
        );
    }

    if yaml_key == "punctuator/digit_separator_action" {
        return make_choice_control(
            str_options(&[("commit", "直接上屏 (commit)"), ("", "不触发直出（留空）")]),
            val,
            true,
        );
    }

    if yaml_key == "speller/auto_clear" {
        return make_choice_control(
            str_options(&[
                ("none", "不自动清空 (none)"),
                ("manual", "手动清空 (manual)"),
                ("auto", "自动清空错码 (auto)"),
                ("max_length", "达最大码长时清空 (max_length)"),
            ]),
            val,
            false,
        );
    }

    if yaml_key == "db_class" || yaml_key.ends_with("/db_class") {
        return make_choice_control(
            str_options(&[
                ("tabledb", "纯文本表数据库 · 支持调频 (tabledb)"),
                ("stabledb", "静态只读文本表 · 不调频 (stabledb)"),
                ("userdb", "默认用户二进制库 (userdb)"),
                ("leveldb", "LevelDB 用户库 (leveldb)"),
            ]),
            val,
            false,
        );
    }

    let is_simplifier_tips = matches!(
        yaml_key,
        "traditionalize/tips"
            | "traditionalization/tips"
            | "simplification/tips"
            | "emoji/tips"
            | "emoji_suggestion/tips"
    ) || (yaml_key.ends_with("/tips")
        && matches!(val.as_str(), Some("none" | "char" | "all")));
    if is_simplifier_tips {
        return make_choice_control(
            str_options(&[
                ("none", "不显示转换提示 (none)"),
                ("char", "仅单字显示提示 (char)"),
                ("all", "全部候选显示提示 (all)"),
            ]),
            val,
            false,
        );
    }

    if yaml_key == "opencc_config" || yaml_key.ends_with("/opencc_config") {
        return make_choice_control(opencc_options(&ctx.opencc_files), val, false);
    }

    if yaml_key == "punctuator/import_preset" {
        return make_choice_control(
            str_options(&[
                ("default", "默认标点 (default)"),
                ("symbols", "含特殊符号表 (symbols)"),
                ("alternative", "备选标点 (alternative)"),
            ]),
            val,
            false,
        );
    }

    if yaml_key == "key_binder/import_preset" || yaml_key == "recognizer/import_preset" {
        return make_choice_control(
            str_options(&[("default", "全局默认预设 (default)")]),
            val,
            false,
        );
    }

    if yaml_key == "reduce_english_filter/mode" {
        return make_choice_control(
            str_options(&[
                ("all", "全部英文词降权 (all)"),
                ("custom", "仅列表词条降权 (custom)"),
                ("none", "禁用降权 (none)"),
            ]),
            val,
            false,
        );
    }

    if yaml_key == "style/candidate_list_layout" {
        return make_choice_control(
            str_options(&[
                ("stacked", "竖排堆叠 (stacked)"),
                ("linear", "横排线性 (linear)"),
            ]),
            val,
            true,
        );
    }

    if yaml_key == "style/text_orientation" {
        return make_choice_control(
            str_options(&[
                ("horizontal", "横向文字 (horizontal)"),
                ("vertical", "竖向文字 (vertical)"),
            ]),
            val,
            true,
        );
    }

    if yaml_key == "style/preedit_type" {
        return make_choice_control(
            str_options(&[
                ("composition", "显示原始编码 (composition)"),
                ("preview", "预览当前选中候选 (preview)"),
                ("preview_all", "预览全部候选 (preview_all)"),
            ]),
            val,
            false,
        );
    }

    if yaml_key == "style/preedit_style" {
        return make_choice_control(
            str_options(&[
                ("composition", "显示原始编码 (composition)"),
                ("preview", "预览转换后文字 (preview)"),
            ]),
            val,
            true,
        );
    }

    if yaml_key == "style/cursor_type" {
        return make_choice_control(
            str_options(&[
                ("insert", "光标位于插入点 (insert)"),
                ("select", "光标位于待转换文本开头 (select)"),
            ]),
            val,
            true,
        );
    }

    if yaml_key == "style/antialias_mode" {
        return make_choice_control(
            str_options(&[
                ("default", "系统默认 (default)"),
                ("force_dword", "强制 ClearType/DWORD (force_dword)"),
                ("cleartype", "ClearType 次像素平滑 (cleartype)"),
                ("grayscale", "灰度平滑 (grayscale)"),
                ("aliased", "禁用抗锯齿 (aliased)"),
            ]),
            val,
            false,
        );
    }

    if yaml_key == "style/hover_type" {
        return make_choice_control(
            str_options(&[
                ("none", "无动作 (none)"),
                ("hilite", "悬停选中候选 (hilite)"),
                ("semi_hilite", "悬停高亮预览 (semi_hilite)"),
            ]),
            val,
            false,
        );
    }

    if yaml_key == "style/layout/align_type" {
        return make_choice_control(
            str_options(&[
                ("top", "顶部对齐 (top)"),
                ("center", "居中对齐 (center)"),
                ("bottom", "底部对齐 (bottom)"),
            ]),
            val,
            false,
        );
    }

    if yaml_key == "style/color_space" {
        return make_choice_control(
            str_options(&[
                ("srgb", "标准 sRGB (srgb)"),
                ("display_p3", "广色域 Display P3 (display_p3)"),
            ]),
            val,
            true,
        );
    }

    if yaml_key == "color_format" || yaml_key.ends_with("/color_format") {
        return make_choice_control(
            str_options(&[
                ("abgr", "ABGR 默认 (abgr)"),
                ("argb", "ARGB (argb)"),
                ("rgba", "RGBA (rgba)"),
            ]),
            val,
            false,
        );
    }

    if yaml_key == "style/color_scheme" || yaml_key == "style/color_scheme_dark" {
        if ctx.is_ibus_file {
            let opts = vec![
                FieldOption {
                    value: Value::Null,
                    label_zh: "系统默认无高亮 (~)".to_string(),
                },
                FieldOption {
                    value: Value::String("aqua".to_string()),
                    label_zh: "碧水 (aqua)".to_string(),
                },
                FieldOption {
                    value: Value::String("azure".to_string()),
                    label_zh: "青天 (azure)".to_string(),
                },
                FieldOption {
                    value: Value::String("ink".to_string()),
                    label_zh: "墨池 (ink)".to_string(),
                },
                FieldOption {
                    value: Value::String("luna".to_string()),
                    label_zh: "明月 (luna)".to_string(),
                },
            ];
            return make_choice_control(opts, val, false);
        }
        if !ctx.color_schemes.is_empty() {
            let opts: Vec<FieldOption> = ctx
                .color_schemes
                .iter()
                .map(|(id, name)| FieldOption {
                    value: Value::String(id.clone()),
                    label_zh: if name.is_empty() {
                        id.clone()
                    } else {
                        format!("{name} ({id})")
                    },
                })
                .collect();
            return make_choice_control(opts, val, false);
        }
    }

    if yaml_key == "var/previously_selected_schema" && !ctx.schemas.is_empty() {
        let opts: Vec<FieldOption> = ctx
            .schemas
            .iter()
            .map(|(id, display)| FieldOption {
                value: Value::String(id.clone()),
                label_zh: if display == id || display.is_empty() {
                    id.clone()
                } else {
                    format!("{display} ({id})")
                },
            })
            .collect();
        return make_choice_control(opts, val, false);
    }

    if let Some(switch_idx) = parse_switch_reset_index(yaml_key) {
        if let Some(states) = ctx.switch_states.get(&switch_idx) {
            if states.len() >= 2 {
                let opts: Vec<FieldOption> = states
                    .iter()
                    .enumerate()
                    .map(|(i, label)| FieldOption {
                        value: Value::Number(Number::from(i)),
                        label_zh: format!("{label} ({i})"),
                    })
                    .collect();
                return make_choice_control(opts, val, true);
            }
        }
        let fallback_opts = vec![
            FieldOption {
                value: Value::Number(Number::from(0)),
                label_zh: "默认状态 0".to_string(),
            },
            FieldOption {
                value: Value::Number(Number::from(1)),
                label_zh: "启用状态 1".to_string(),
            },
        ];
        return make_choice_control(fallback_opts, val, true);
    }

    // 2. Boolean radio controls with domain-appropriate Chinese labels.
    if let Value::Bool(b) = val {
        let (true_label, false_label) = bool_labels_for_key(yaml_key);
        return FieldControl::Radio {
            options: [
                FieldOption {
                    value: Value::Bool(true),
                    label_zh: true_label.to_string(),
                },
                FieldOption {
                    value: Value::Bool(false),
                    label_zh: false_label.to_string(),
                },
            ],
            selected_b: !*b,
        };
    }

    // 3. Bounded integer spinboxes.
    if let Some((min, max)) = int_bounds_for_key(yaml_key) {
        if let Some(n) = val.as_i64() {
            if let Ok(n32) = i32::try_from(n) {
                if (min..=max).contains(&n32) {
                    return FieldControl::Int {
                        value: n32,
                        min,
                        max,
                    };
                }
            }
        }
    }

    // 4. Fallback raw/scalar text editor.
    let is_complex_yaml = matches!(val, Value::Sequence(_) | Value::Mapping(_) | Value::Tagged(_));
    let value = match val {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => format_scalar_string_for_input(s),
        Value::Sequence(_) | Value::Mapping(_) => format_flow_yaml(val),
        Value::Tagged(tagged) => format!("!{} {}", tagged.tag, format_flow_yaml(&tagged.value)),
    };
    FieldControl::Text {
        value,
        is_complex_yaml,
    }
}

/// Formats a scalar string cleanly for single-line form editing while preserving YAML round-trip safety.
fn format_scalar_string_for_input(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    let needs_quotes = s.starts_with(char::is_whitespace)
        || s.ends_with(char::is_whitespace)
        || s.contains(['\n', '\r', '\t', '#'])
        || s.contains(": ")
        || s.starts_with(['[', '{', '"', '\'', '!', '&', '*', '@', '`', '|', '>', '%'])
        || s.starts_with("- ")
        || matches!(s, "true" | "false" | "null" | "~" | "yes" | "no" | "on" | "off")
        || s.parse::<i64>().is_ok()
        || s.parse::<f64>().is_ok();

    if needs_quotes {
        serde_json::to_string(s).unwrap_or_else(|_| s.to_string())
    } else {
        s.to_string()
    }
}

/// Formats any `serde_yaml_ng::Value` as a compact single-line flow YAML string.
pub fn format_flow_yaml(val: &Value) -> String {
    match val {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => {
            if s.is_empty()
                || s.contains([',', '[', ']', '{', '}', ':', '#', '\n', '\r', '\t'])
                || s.starts_with(char::is_whitespace)
                || s.ends_with(char::is_whitespace)
                || matches!(s.as_str(), "true" | "false" | "null" | "~")
                || s.parse::<i64>().is_ok()
                || s.parse::<f64>().is_ok()
            {
                serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
            } else {
                s.clone()
            }
        }
        Value::Sequence(seq) => {
            let parts: Vec<String> = seq.iter().map(format_flow_yaml).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Mapping(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{}: {}", format_flow_yaml(k), format_flow_yaml(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Value::Tagged(tagged) => format!("!{} {}", tagged.tag, format_flow_yaml(&tagged.value)),
    }
}

/// Parses an edited form text value back into a typed `serde_yaml_ng::Value`.
pub fn parse_edited_value(raw: &str) -> Result<Value, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Value::String(String::new()));
    }
    parse_rime_yaml_lenient(trimmed)
}

/// Groups a YAML key under a readable Chinese section header.
pub fn section_zh_for_key(yaml_key: &str) -> String {
    let first = yaml_key.split('/').next().unwrap_or("");
    match first {
        "schema" | "config_version" => "方案基础信息",
        "switches" => "方案状态开关",
        "menu" | "switcher" | "schema_list" => "候选菜单与方案选单",
        "ascii_composer" => "中英文切换按键",
        "key_binder" | "navigator" | "editor" => "快捷键与光标控制",
        "engine" => "输入引擎流水线",
        "speller" => "拼写与编码规则",
        "translator" => "主翻译器与词典",
        "punctuator" | "recognizer" => "标点与模式识别",
        "traditionalize"
        | "traditionalization"
        | "simplification"
        | "emoji"
        | "emoji_suggestion" => "简繁与表情转换",
        "custom_phrase"
        | "melt_eng"
        | "cn_en"
        | "date_translator"
        | "lunar"
        | "lunar_template"
        | "uuid"
        | "reverse_lookup"
        | "radical_lookup"
        | "pin_cand_filter"
        | "reduce_english_filter"
        | "long_word_filter" => "扩展词典与过滤组件",
        "style"
        | "preset_color_schemes"
        | "show_notifications"
        | "show_notifications_when"
        | "show_notifications_time"
        | "keyboard_layout"
        | "chord_duration"
        | "global_ascii"
        | "app_options" => "前端外观与交互",
        "var" => "用户运行时状态",
        "distribution_code_name"
        | "distribution_name"
        | "distribution_version"
        | "install_time"
        | "installation_id"
        | "rime_version"
        | "sync_dir"
        | "update_time" => "安装与同步元数据",
        _ => "其他配置项",
    }
    .to_string()
}

fn exact_key_zh(key: &str) -> Option<&'static str> {
    Some(match key {
        // config metadata / schema header
        "config_version" => "配置版本",
        "schema/schema_id" => "方案标识",
        "schema/name" => "方案名称",
        "schema/version" => "方案版本",
        "schema/author" => "方案作者",
        "schema/description" => "方案说明",
        "schema/dependencies" => "依赖方案列表",
        "schema_list" => "启用方案列表",
        // switcher & menu
        "switcher/caption" => "方案选单标题",
        "switcher/hotkeys" => "方案选单呼出热键",
        "switcher/save_options" => "自动保存的开关选项",
        "switcher/fold_options" => "折叠方案选单开关",
        "switcher/abbreviate_options" => "缩写开关状态名称",
        "switcher/option_list_separator" => "开关选项分隔符",
        "menu/page_size" => "每页候选词数量",
        "menu/alternative_select_keys" => "候选词选字键",
        "menu/alternative_select_labels" => "候选词序号标签",
        "menu/select_comment_pattern" => "注解上屏正则",
        "menu/page_down_cycle" => "末页继续翻页循环",
        // ascii composer & key binder
        "ascii_composer/good_old_caps_lock" => "传统大小写锁定行为",
        "ascii_composer/switch_key/Caps_Lock" => "大小写锁键切换行为",
        "ascii_composer/switch_key/Shift_L" => "左 Shift 切换行为",
        "ascii_composer/switch_key/Shift_R" => "右 Shift 切换行为",
        "ascii_composer/switch_key/Control_L" => "左 Ctrl 切换行为",
        "ascii_composer/switch_key/Control_R" => "右 Ctrl 切换行为",
        "ascii_composer/switch_key/Eisu_toggle" => "英数键切换行为",
        "ascii_composer/switch_key" => "中英文切换按键映射",
        "key_binder/import_preset" => "快捷键预设导入",
        "key_binder/bindings" => "快捷键绑定列表",
        "key_binder/bindings/+" => "追加快捷键绑定列表",
        "key_binder/search_key_bindings" => "搜索快捷键绑定",
        "key_binder/select_first_character" => "以词定字首字键",
        "key_binder/select_last_character" => "以词定字末字键",
        "navigator/bindings" => "导航按键绑定表",
        "editor/bindings" => "编辑器按键绑定表",
        // engine & speller & translator
        "engine/processors" => "输入处理器流水线",
        "engine/segmentors" => "输入分词器流水线",
        "engine/translators" => "候选翻译器流水线",
        "engine/filters" => "候选过滤器流水线",
        "speller/alphabet" => "有效编码字母表",
        "speller/initials" => "编码首字母表",
        "speller/finals" => "编码尾字母表",
        "speller/delimiter" => "音节分隔符",
        "speller/algebra" => "拼写运算规则",
        "speller/auto_select" => "顶字自动上屏",
        "speller/auto_select_pattern" => "自动上屏匹配正则",
        "speller/auto_clear" => "编码错误自动清空时机",
        "speller/max_code_length" => "最大码长限制",
        "speller/use_space" => "空格参与编码",
        "translator/dictionary" => "主词库名称",
        "translator/prism" => "拼写棱镜文件名",
        "translator/packs" => "附加词典包列表",
        "translator/initial_quality" => "主翻译器初始权重",
        "translator/spelling_hints" => "拼音提示音节数",
        "translator/always_show_comments" => "始终显示候选注解",
        "translator/preedit_format" => "编码区显示格式规则",
        "translator/comment_format" => "候选注解格式规则",
        "translator/enable_user_dict" => "启用用户词典",
        "translator/enable_encoder" => "启用自动造词",
        "translator/encode_commit_history" => "从历史提交自动造词",
        "translator/max_phrase_length" => "自动造词最大字数",
        "translator/user_dict" => "用户词典名称",
        "translator/db_class" => "词典数据库类型",
        "translator/disable_user_dict_for_patterns" => "禁用调频的编码正则",
        "translator/enable_sentence" => "启用整句输入",
        "translator/enable_completion" => "启用编码补全",
        "translator/enable_word_completion" => "长词自动补全",
        "translator/sentence_over_completion" => "编码补全时保留整句",
        "translator/enable_correction" => "启用模糊拼写纠错",
        "translator/contextual_suggestions" => "启用八股文上下文调优",
        "translator/max_homophones" => "上下文参考同音字数",
        "translator/max_homographs" => "上下文参考多音字数",
        // punctuator & recognizer
        "punctuator/__include" => "标点模块继承引用",
        "punctuator/import_preset" => "标点预设导入",
        "punctuator/full_shape" => "全角标点映射表",
        "punctuator/half_shape" => "半角标点映射表",
        "punctuator/symbols" => "特殊符号与颜文字映射表",
        "punctuator/digit_separators" => "数字后标点直出字符",
        "punctuator/digit_separator_action" => "数字后标点处理动作",
        "recognizer/import_preset" => "识别器预设导入",
        "recognizer/patterns/email" => "识别器 · 电子邮箱正则",
        "recognizer/patterns/url" => "识别器 · 网址正则",
        "recognizer/patterns/uppercase" => "识别器 · 大写字母直通正则",
        "recognizer/patterns/punct" => "识别器 · 特殊符号引导正则",
        "recognizer/patterns/reverse_lookup" => "识别器 · 笔画部首反查正则",
        "recognizer/patterns/unicode" => "识别器 · 统一码输入正则",
        "recognizer/patterns/number" => "识别器 · 中文数字大写正则",
        "recognizer/patterns/gregorian_to_lunar" => "识别器 · 公历转农历正则",
        "recognizer/patterns/calculator" => "识别器 · 计算器引导正则",
        // rime-ice / lua / filters / opencc
        "date_translator/date" => "日期快捷触发词",
        "date_translator/time" => "时间快捷触发词",
        "date_translator/week" => "星期快捷触发词",
        "date_translator/datetime" => "ISO 时间触发词",
        "date_translator/timestamp" => "时间戳触发词",
        "date_translator/datezh" => "中文日期触发词",
        "date_translator/dateen" => "英文日期触发词",
        "lunar" => "农历快捷触发词",
        "lunar_template" => "农历输出格式模板",
        "uuid" => "UUID 快捷触发词",
        "long_word_filter/count" => "长词优先前置词数",
        "long_word_filter/idx" => "长词优先插入起始位置",
        "reduce_english_filter/mode" => "英文降权过滤模式",
        "reduce_english_filter/idx" => "英文降权目标位置",
        "reduce_english_filter/words" => "需降权英文词表",
        "pin_cand_filter" => "置顶候选词规则",
        "custom_phrase/dictionary" => "自定义短语词表",
        "custom_phrase/user_dict" => "自定义短语用户词表",
        "custom_phrase/db_class" => "自定义短语库格式",
        "custom_phrase/enable_completion" => "自定义短语启用补全",
        "custom_phrase/enable_sentence" => "自定义短语启用整句",
        "custom_phrase/initial_quality" => "自定义短语权重",
        "melt_eng/dictionary" => "英文混输词典",
        "melt_eng/enable_sentence" => "英文混输启用整句",
        "melt_eng/enable_completion" => "英文混输启用补全",
        "melt_eng/enable_user_dict" => "英文混输用户词典",
        "melt_eng/initial_quality" => "英文混输权重",
        "melt_eng/comment_format" => "英文混输注解格式",
        "cn_en/dictionary" => "中英混合短语词典",
        "cn_en/user_dict" => "中英混合用户词典",
        "cn_en/db_class" => "中英混合库格式",
        "cn_en/enable_completion" => "中英混合启用补全",
        "cn_en/enable_sentence" => "中英混合启用整句",
        "cn_en/initial_quality" => "中英混合权重",
        "cn_en/comment_format" => "中英混合注解格式",
        "traditionalize/opencc_config" | "traditionalization/opencc_config" => "繁简转换配置",
        "traditionalize/option_name" | "traditionalization/option_name" => "繁简转换开关名",
        "traditionalize/tips" | "traditionalization/tips" => "繁简转换注解提示范围",
        "traditionalize/tags" | "traditionalization/tags" => "繁简转换生效标签",
        "emoji/opencc_config" | "emoji_suggestion/opencc_config" => "表情符号转换配置",
        "emoji/option_name" | "emoji_suggestion/option_name" => "表情符号开关名",
        "emoji/tips" | "emoji_suggestion/tips" => "表情符号注解提示范围",
        "emoji/inherit_comment" => "表情保留原候选注解",
        "radical_lookup/dictionary" => "部件拆字反查词典",
        "radical_lookup/enable_user_dict" => "部件拆字用户词典",
        "radical_lookup/prefix" => "部件拆字引导前缀",
        "radical_lookup/tips" => "部件拆字模式提示",
        "radical_lookup/comment_format" => "部件拆字注解格式",
        "reverse_lookup/dictionary" => "反查词典名称",
        "reverse_lookup/enable_completion" => "反查启用编码补全",
        "reverse_lookup/prefix" => "反查引导前缀",
        "reverse_lookup/suffix" => "反查结束后缀",
        "reverse_lookup/tips" => "反查模式提示词",
        "reverse_lookup/preedit_format" => "反查编码显示格式",
        "reverse_lookup/comment_format" => "反查注解显示格式",
        // fcitx5 / squirrel / weasel / ibus frontend keys
        "keyboard_layout" => "物理英文键盘布局",
        "chord_duration" => "并击按键判定时长",
        "show_notifications" => "状态变化气泡通知",
        "show_notifications_when" => "状态通知触发条件",
        "show_notifications_time" => "状态通知显示时长 (ms)",
        "show_notifications_via_caps" => "Caps 通知方式",
        "global_ascii" => "中英文状态全局共享",
        "style/color_scheme" => "浅色配色方案",
        "style/color_scheme_dark" => "深色配色方案",
        "style/horizontal" => "候选栏排列方向",
        "style/inline_preedit" => "行内嵌入式编码预览",
        "style/inline_candidate" => "行内预览高亮候选词",
        "style/preedit_type" => "编码区显示内容类型",
        "style/preedit_style" => "IBus 预编辑文本样式",
        "style/cursor_type" => "IBus 内嵌光标位置",
        "style/font_face" => "候选字体",
        "style/font_point" => "候选字号",
        "style/label_font_face" => "序号字体",
        "style/label_font_point" => "序号字号",
        "style/comment_font_face" => "注解字体",
        "style/comment_font_point" => "注解字号",
        "style/display_tray_icon" => "显示独立托盘图标",
        "style/fullscreen" => "全屏候选窗口",
        "style/translucency" => "半透明磨砂候选框",
        "style/mutual_exclusive" => "切换时保持配色互斥",
        "style/memorize_size" => "记忆窗口位置吸附边缘",
        "style/show_paging" => "显示翻页指示箭头",
        "style/candidate_list_layout" => "候选列表排版方式",
        "style/text_orientation" => "文字书写方向",
        "style/vertical_text" => "启用竖排文本",
        "style/vertical_text_left_to_right" => "竖排文字从左向右排布",
        "style/vertical_text_with_wrap" => "竖排模式自动换列",
        "style/vertical_auto_reverse" => "窗口在光标上方时倒序",
        "style/label_format" => "候选序号格式模板",
        "style/candidate_format" => "候选条目格式模板",
        "style/mark_text" => "当前高亮候选标记字符",
        "style/ascii_tip_follow_cursor" => "英文提示跟随鼠标位置",
        "style/enhanced_position" => "无法定位时左上角显示窗口",
        "style/antialias_mode" => "字体抗锯齿渲染模式",
        "style/candidate_abbreviate_length" => "候选词超长省略阈值",
        "style/mouse_hover_ms" => "鼠标悬停选词延迟 (ms)",
        "style/hover_type" => "鼠标悬停候选框动作",
        "style/paging_on_scroll" => "候选框滚轮滚动行为",
        "style/click_to_capture" => "点击候选词自动截图",
        "style/color_space" => "窗口色彩空间",
        "style/corner_radius" => "窗口外边框圆角半径",
        "style/hilited_corner_radius" => "高亮背景圆角半径",
        "style/border_height" => "窗口边框高度边距",
        "style/border_width" => "窗口边框宽度边距",
        "style/line_spacing" => "竖排候选项行间距",
        "style/spacing" => "编码区与候选区间距",
        "style/shadow_size" => "窗口阴影扩散大小",
        "style/layout/baseline" => "字体基线百分比偏移",
        "style/layout/linespacing" => "行距百分比偏移",
        "style/layout/align_type" => "序号词条注解对齐方式",
        "style/layout/min_width" => "窗口最小宽度",
        "style/layout/max_width" => "窗口最大宽度",
        "style/layout/min_height" => "窗口最小高度",
        "style/layout/max_height" => "窗口最大高度",
        "style/layout/border_width" => "窗口边框宽度",
        "style/layout/margin_x" => "水平内边距",
        "style/layout/margin_y" => "垂直内边距",
        "style/layout/spacing" => "编码与候选区间距",
        "style/layout/candidate_spacing" => "候选词间距",
        "style/layout/hilite_spacing" => "序号与词条间距",
        "style/layout/hilite_padding" => "高亮背景内边距",
        "style/layout/corner_radius" => "窗口圆角半径",
        "style/layout/round_corner" => "高亮块圆角半径",
        "style/layout/shadow_radius" => "阴影模糊半径",
        "style/layout/shadow_offset_x" => "阴影水平偏移",
        "style/layout/shadow_offset_y" => "阴影垂直偏移",
        "preset_color_schemes" => "预设皮肤配色方案表",
        "app_options" => "按应用单独预设模式",
        // user.yaml & installation.yaml
        "var/last_build_time" => "最近构建部署时间戳",
        "var/previously_selected_schema" => "上次使用的输入方案",
        "var/schema_access_time" => "各方案最近使用时间戳",
        "var/option/ascii_mode" => "默认中英文状态",
        "var/option/full_shape" => "默认全角半角状态",
        "var/option/ascii_punct" => "默认中英文标点状态",
        "var/option/simplification" => "默认简繁转换状态",
        "var/option/traditionalization" => "默认繁简转换状态",
        "var/option/emoji" => "默认表情符号开关",
        "var/option/charset_filter" => "默认字符集过滤开关",
        "var/option/single_char" | "var/option/search_single_char" => "默认单字模式开关",
        "distribution_code_name" => "发行前端代号",
        "distribution_name" => "发行前端名称",
        "distribution_version" => "发行前端版本",
        "install_time" => "首次安装时间",
        "installation_id" => "同步目录标识",
        "rime_version" => "librime 内核版本",
        "sync_dir" => "用户数据同步目录",
        "update_time" => "最后更新时间",
        _ => return None,
    })
}

fn segment_to_zh(seg: &str) -> String {
    if let Some(idx_str) = seg.strip_prefix('@') {
        if let Ok(idx) = idx_str.parse::<usize>() {
            return format!("第 {} 项", idx + 1);
        }
    }

    let exact_seg = match seg {
        "schema" => Some("方案信息"),
        "switches" => Some("方案状态开关"),
        "switcher" => Some("方案选单"),
        "menu" => Some("候选菜单"),
        "ascii_composer" => Some("中英按键切换"),
        "switch_key" => Some("切换快捷键"),
        "key_binder" => Some("快捷键绑定"),
        "engine" => Some("输入引擎流水线"),
        "speller" => Some("拼写器"),
        "translator" => Some("主翻译器"),
        "punctuator" => Some("标点转换器"),
        "recognizer" => Some("输入识别器"),
        "patterns" => Some("匹配正则规则"),
        "reverse_lookup" => Some("反查"),
        "radical_lookup" => Some("部件拆字"),
        "radical_reverse_lookup" => Some("部件反查"),
        "custom_phrase" => Some("自定义短语"),
        "melt_eng" => Some("英文混输"),
        "cn_en" => Some("中英混合"),
        "emoji" | "emoji_suggestion" => Some("表情符号"),
        "traditionalize" | "traditionalization" => Some("繁简转换"),
        "simplification" => Some("简体转换"),
        "date_translator" => Some("日期时间输入"),
        "long_word_filter" => Some("长词优先滤镜"),
        "pin_cand_filter" => Some("置顶候选词"),
        "reduce_english_filter" => Some("降权生僻英文词"),
        "unicode" => Some("统一码输入"),
        "number" => Some("大写数字输入"),
        "gregorian_to_lunar" => Some("公历转农历"),
        "calculator" => Some("计算器"),
        "corrector" => Some("错音纠错"),
        "search" => Some("辅助码反查"),
        "lua_translator" => Some("Lua 翻译脚本"),
        "lua_filter" => Some("Lua 过滤脚本"),
        "lua_processor" => Some("Lua 处理脚本"),
        "style" => Some("外观样式"),
        "layout" => Some("窗口布局"),
        "var" => Some("运行时变量"),
        "option" => Some("开关记录"),
        "app_options" => Some("应用专属开关"),
        "preset_color_schemes" => Some("配色方案表"),
        "editor" => Some("编辑器按键"),
        "navigator" => Some("导航按键"),
        // common leaf words
        "name" => Some("内部名称"),
        "reset" => Some("默认初始值"),
        "states" => Some("状态文本"),
        "abbrev" => Some("状态缩写"),
        "options" => Some("互斥选项列表"),
        "prefix" => Some("引导前缀"),
        "suffix" => Some("结束后缀"),
        "tips" => Some("提示标签"),
        "tag" => Some("分段标签"),
        "tags" => Some("生效标签"),
        "option_name" => Some("关联开关名"),
        "opencc_config" => Some("OpenCC 配置文件"),
        "dictionary" => Some("词典名称"),
        "prism" => Some("棱镜文件名"),
        "user_dict" => Some("用户词典"),
        "db_class" => Some("数据库类型"),
        "initial_quality" => Some("初始优先级权重"),
        "spelling_hints" => Some("提示音节数"),
        "always_show_comments" => Some("始终显示注解"),
        "preedit_format" => Some("编码显示规则"),
        "comment_format" => Some("注解显示规则"),
        "enable_user_dict" => Some("启用用户词典"),
        "enable_encoder" => Some("启用自动造词"),
        "enable_sentence" => Some("启用整句"),
        "enable_completion" => Some("启用补全"),
        "enable_correction" => Some("启用纠错"),
        "max_phrase_length" => Some("最大造词长度"),
        "disable_user_dict_for_patterns" => Some("禁用调频正则"),
        "import_preset" => Some("导入预设"),
        "bindings" => Some("按键绑定"),
        "alphabet" => Some("编码字母表"),
        "initials" => Some("首字母表"),
        "finals" => Some("尾字母表"),
        "delimiter" => Some("音节分隔符"),
        "algebra" => Some("拼写运算"),
        "auto_select" => Some("自动上屏"),
        "auto_select_pattern" => Some("自动上屏正则"),
        "auto_clear" => Some("自动清码时机"),
        "max_code_length" => Some("最大码长"),
        "page_size" => Some("每页候选数"),
        "hotkeys" => Some("呼出热键"),
        "caption" => Some("标题文本"),
        "email" => Some("电子邮箱"),
        "url" => Some("网址"),
        "uppercase" => Some("大写字母"),
        "punct" => Some("特殊符号"),
        "ascii_mode" => Some("英文模式"),
        "full_shape" => Some("全角模式"),
        "ascii_punct" => Some("英文标点"),
        "charset_filter" => Some("字符集过滤"),
        "single_char" | "search_single_char" => Some("单字模式"),
        "color_scheme" => Some("浅色主题"),
        "color_scheme_dark" => Some("深色主题"),
        "horizontal" => Some("横向候选栏"),
        "inline_preedit" => Some("行内预编辑"),
        "font_face" => Some("字体"),
        "font_point" => Some("字号"),
        "comment_text" => Some("默认注解文本"),
        "inherit_comment" => Some("保留原始注解"),
        "__include" => Some("配置节点引用"),
        "__patch" => Some("内联补丁节点"),
        _ => None,
    };

    if let Some(zh) = exact_seg {
        return zh.to_string();
    }

    let tokens: Vec<&str> = seg.split('_').filter(|t| !t.is_empty()).collect();
    if tokens.len() > 1 {
        let mut translated = Vec::new();
        let mut hit_count = 0;
        for tok in &tokens {
            let zh_tok = match *tok {
                "enable" => Some("启用"),
                "disable" => Some("禁用"),
                "max" => Some("最大"),
                "min" => Some("最小"),
                "auto" => Some("自动"),
                "user" => Some("用户"),
                "dict" => Some("词典"),
                "schema" => Some("方案"),
                "list" => Some("列表"),
                "mode" => Some("模式"),
                "key" | "keys" => Some("按键"),
                "font" => Some("字体"),
                "color" => Some("颜色"),
                "scheme" => Some("配色"),
                "width" => Some("宽度"),
                "height" => Some("高度"),
                "spacing" => Some("间距"),
                "padding" => Some("内边距"),
                "margin" => Some("外边距"),
                "border" => Some("边框"),
                "radius" => Some("圆角"),
                "comment" | "comments" => Some("注解"),
                "candidate" | "candidates" => Some("候选词"),
                "preedit" => Some("预编辑"),
                "label" => Some("序号"),
                "hilite" => Some("高亮"),
                "back" => Some("背景"),
                "text" => Some("文字"),
                "select" => Some("选词"),
                "filter" => Some("过滤器"),
                "translator" => Some("翻译器"),
                "processor" => Some("处理器"),
                "segmentor" => Some("分词器"),
                "pattern" | "patterns" => Some("正则"),
                "format" => Some("格式"),
                "prefix" => Some("前缀"),
                "suffix" => Some("后缀"),
                "option" | "options" => Some("选项"),
                "default" => Some("默认"),
                "custom" => Some("自定义"),
                "lookup" => Some("反查"),
                "reverse" => Some("反向"),
                "phrase" => Some("短语"),
                "history" => Some("历史"),
                "commit" => Some("上屏"),
                "time" => Some("时间"),
                "dir" => Some("目录"),
                "path" => Some("路径"),
                "show" => Some("显示"),
                "hide" => Some("隐藏"),
                "dark" => Some("深色"),
                "light" => Some("浅色"),
                _ => None,
            };
            if let Some(z) = zh_tok {
                hit_count += 1;
                translated.push(z.to_string());
            } else {
                translated.push((*tok).to_string());
            }
        }
        if hit_count > 0 {
            return format!("配置项：{}", translated.join(" "));
        }
    }

    format!("自定义键：{seg}")
}

/// Converts any YAML key path into a Chinese label matching 1-to-1 with `yaml_key`.
pub fn yaml_key_to_zh_label(yaml_key: &str) -> String {
    if let Some(exact) = exact_key_zh(yaml_key) {
        return exact.to_string();
    }

    let parts: Vec<&str> = yaml_key.split('/').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return "根配置项".to_string();
    }

    let zh_parts: Vec<String> = parts.iter().map(|p| segment_to_zh(p)).collect();
    zh_parts.join(" · ")
}

fn make_unique_zh_label(
    base_label: &str,
    yaml_key: &str,
    used_labels: &mut HashSet<String>,
) -> String {
    if used_labels.insert(base_label.to_string()) {
        return base_label.to_string();
    }
    let disambiguated = format!("{base_label}〔键：{yaml_key}〕");
    if used_labels.insert(disambiguated.clone()) {
        return disambiguated;
    }
    let mut seq = 2usize;
    loop {
        let candidate = format!("{base_label}〔第 {seq} 项：{yaml_key}〕");
        if used_labels.insert(candidate.clone()) {
            return candidate;
        }
        seq += 1;
    }
}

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

fn load_existing_mapping(path: &Path) -> Result<Mapping, String> {
    if !path.is_file() {
        return Ok(Mapping::new());
    }
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("读取 {} 失败：{err}", path.display()))?;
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

fn save_edits_to_patch_file(
    user_dir: &Path,
    custom_filename: &str,
    edits: &BTreeMap<String, Value>,
) -> Result<Option<PathBuf>, String> {
    let target_path = user_dir.join(custom_filename);
    let mut root_map = load_existing_mapping(&target_path)?;

    let mut patch_map = match root_map.remove(Value::String("patch".to_string())) {
        Some(Value::Mapping(m)) => m,
        _ => Mapping::new(),
    };

    for (yaml_key, val) in edits {
        apply_patch_entry(&mut patch_map, yaml_key, val.clone());
    }

    root_map.insert(Value::String("patch".to_string()), Value::Mapping(patch_map));

    let body = serde_yaml_ng::to_string(&Value::Mapping(root_map))
        .map_err(|err| format!("序列化 {custom_filename} 失败：{err}"))?;
    let content = format!("# Managed by Rime Desktop (unmanaged keys are preserved)\n{body}");
    save_yaml_with_backup(user_dir, custom_filename, &content)
}

fn apply_patch_entry(patch_map: &mut Mapping, yaml_key: &str, val: Value) {
    let segments: Vec<&str> = yaml_key.split('/').filter(|s| !s.is_empty()).collect();
    for split_idx in (1..segments.len()).rev() {
        let prefix = segments[..split_idx].join("/");
        let prefix_key = Value::String(prefix);
        if matches!(patch_map.get(&prefix_key), Some(Value::Mapping(_))) {
            if let Some(Value::Mapping(sub_map)) = patch_map.get_mut(&prefix_key) {
                set_nested_mapping_path(sub_map, &segments[split_idx..], val);
                return;
            }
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
    let mut root_map = load_existing_mapping(&target_path)?;

    for (yaml_key, val) in edits {
        let segments: Vec<&str> = yaml_key.split('/').filter(|s| !s.is_empty()).collect();
        set_nested_mapping_path(&mut root_map, &segments, val.clone());
    }

    let content = serde_yaml_ng::to_string(&Value::Mapping(root_map))
        .map_err(|err| format!("序列化 {filename} 失败：{err}"))?;
    save_yaml_with_backup(user_dir, filename, &content)
}

/// Ensures a user-owned `.custom.yaml` file exists on disk before launching an external editor.
pub fn ensure_openable_file(profile: &RimeProfile, entry: &AdvancedFileEntry) -> Result<PathBuf, String> {
    if entry.open_path.is_file() {
        return Ok(entry.open_path.clone());
    }
    if let Some(src) = &entry.source_path {
        if src.is_file() {
            return Ok(src.clone());
        }
    }
    match &entry.save_target {
        AdvancedSaveTarget::DirectPatchFile(target_name) => {
            fs::create_dir_all(&profile.user_dir)
                .map_err(|err| format!("创建用户目录 {} 失败：{err}", profile.user_dir.display()))?;
            let path = profile.user_dir.join(target_name);
            if !path.exists() {
                fs::write(&path, "patch:\n")
                    .map_err(|err| format!("初始化 {} 失败：{err}", path.display()))?;
            }
            Ok(path)
        }
        _ => Err(format!("找不到可打开的配置文件：{}", entry.open_path.display())),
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
            PendingAdvancedEdit::RawText(text_val) => parse_edited_value(text_val).map_err(|err| {
                let zh = yaml_key_to_zh_label(yaml_key);
                format!("字段“{zh}”({yaml_key}) 的值无效：{err}")
            })?,
        };
        compiled.insert(yaml_key.clone(), parsed);
    }
    Ok(compiled)
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert!(fields
            .iter()
            .any(|f| f.yaml_key == "schema/name" && f.label_zh == "方案名称"));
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
                assert!(options[*selected_index]
                    .label_zh
                    .contains("当前自定义值"));
            }
            other => panic!("expected Select preserving custom value, got {other:?}"),
        }

        let _ = fs::remove_dir_all(root);
    }
}
