use serde_yaml_ng::Value;

use crate::core::yaml_io::parse_rime_yaml_lenient;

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

pub(super) fn flatten_yaml_value(
    prefix: &str,
    val: &Value,
    depth: usize,
    out: &mut Vec<(String, Value)>,
) {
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

pub(super) fn yaml_key_to_string(k: &Value) -> String {
    match k {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_string(),
        other => format_flow_yaml(other),
    }
}

/// Formats a scalar string cleanly for single-line form editing while preserving YAML round-trip safety.
pub(super) fn format_scalar_string_for_input(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    let needs_quotes = s.starts_with(char::is_whitespace)
        || s.ends_with(char::is_whitespace)
        || s.contains(['\n', '\r', '\t', '#'])
        || s.contains(": ")
        || s.starts_with(['[', '{', '"', '\'', '!', '&', '*', '@', '`', '|', '>', '%'])
        || s.starts_with("- ")
        || matches!(
            s,
            "true" | "false" | "null" | "~" | "yes" | "no" | "on" | "off"
        )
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
