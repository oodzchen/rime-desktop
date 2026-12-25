use serde_yaml_ng::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SchemaEntry {
    pub schema_id: String,
    pub display_name: String,
    pub is_user: bool,
}

/// Built-in fallback names for common Rime schema IDs when a schema file omits `schema/name`.
pub fn known_schema_name(schema_id: &str) -> Option<&'static str> {
    match schema_id {
        "rime_ice" => Some("雾凇拼音"),
        "double_pinyin" => Some("自然码双拼"),
        "double_pinyin_flypy" => Some("小鹤双拼"),
        "double_pinyin_mspy" => Some("微软双拼"),
        "double_pinyin_abc" => Some("智能 ABC 双拼"),
        "double_pinyin_sogou" => Some("搜狗双拼"),
        "double_pinyin_ziguang" => Some("紫光双拼"),
        "double_pinyin_jiajia" => Some("拼音加加双拼"),
        "luna_pinyin" => Some("朙月拼音"),
        "luna_pinyin_simp" => Some("朙月拼音·简化字"),
        "luna_pinyin_fluency" => Some("朙月拼音·语句流"),
        "luna_pinyin_tw" => Some("朙月拼音·台湾正体"),
        "luna_quanpin" => Some("全拼"),
        "terra_pinyin" => Some("地球拼音"),
        "wanxiang" => Some("万象拼音"),
        "wanxiang_t9" => Some("万象九键"),
        "t9" => Some("中文九键"),
        "cangjie5" => Some("仓颉五代"),
        "wubi86" => Some("五笔86"),
        "wubi98" => Some("五笔98"),
        "bopomofo" => Some("注音"),
        "stroke" => Some("五笔画"),
        _ => None,
    }
}

fn strip_parentheses(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut depth = 0usize;
    for ch in input.chars() {
        match ch {
            '(' | '（' => depth += 1,
            ')' | '）' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_string()
}

pub fn is_auxiliary_schema(schema_id: &str) -> bool {
    let lower = schema_id.to_lowercase();
    lower == "melt_eng"
        || lower == "radical_pinyin"
        || lower.contains("abbrev")
        || lower.contains("mixedcode")
        || lower.contains("phrase")
        || lower.contains("reverse")
        || lower.ends_with("_english")
        || lower.ends_with("_charset")
}

/// Returns `true` if `<schema_id>.schema.yaml` exists in `user_dir` or any `shared_dirs`.
pub fn schema_file_exists(user_dir: &Path, shared_dirs: &[PathBuf], schema_id: &str) -> bool {
    if schema_id.is_empty() {
        return false;
    }
    let fname = format!("{schema_id}.schema.yaml");
    if user_dir.join(&fname).is_file() {
        return true;
    }
    shared_dirs.iter().any(|dir| dir.join(&fname).is_file())
}

/// Scans `*.schema.yaml` in `user_dir` and `shared_dirs` (user dir takes precedence),
/// ordering preferred/configured schemas first and ensuring unique, parenthesis-free display names.
pub fn scan_schemas(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
    preferred_ids: &[String],
) -> Vec<SchemaEntry> {
    let mut found: HashMap<String, SchemaEntry> = HashMap::new();

    scan_dir(user_dir, true, &mut found);
    for shared in shared_dirs {
        scan_dir(shared, false, &mut found);
    }

    let preferred_rank: HashMap<&str, usize> = preferred_ids
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();

    let mut list: Vec<SchemaEntry> = found.into_values().collect();
    list.sort_by(|a, b| {
        let a_pref = preferred_rank.get(a.schema_id.as_str()).copied();
        let b_pref = preferred_rank.get(b.schema_id.as_str()).copied();
        let a_aux = is_auxiliary_schema(&a.schema_id);
        let b_aux = is_auxiliary_schema(&b.schema_id);

        // 1. Schemas in preferred_ids (active / schema_list) first in their exact order.
        // 2. Non-auxiliary user schemas next.
        // 3. Non-auxiliary shared schemas next.
        // 4. Auxiliary schemas last.
        let a_group = if a_pref.is_some() {
            0
        } else if a.is_user && !a_aux {
            1
        } else if !a.is_user && !a_aux {
            2
        } else {
            3
        };
        let b_group = if b_pref.is_some() {
            0
        } else if b.is_user && !b_aux {
            1
        } else if !b.is_user && !b_aux {
            2
        } else {
            3
        };

        a_group
            .cmp(&b_group)
            .then_with(|| a_pref.cmp(&b_pref))
            .then_with(|| a.schema_id.cmp(&b.schema_id))
    });

    // Disambiguate duplicate display names without using parentheses.
    let mut counts: HashMap<String, usize> = HashMap::new();
    for item in &list {
        *counts.entry(item.display_name.clone()).or_insert(0) += 1;
    }
    let dup_names: HashSet<String> = counts
        .into_iter()
        .filter(|(_, c)| *c > 1)
        .map(|(n, _)| n)
        .collect();
    for item in &mut list {
        if dup_names.contains(&item.display_name) && item.display_name != item.schema_id {
            item.display_name = format!("{} - {}", item.display_name, item.schema_id);
        }
    }

    list
}

fn scan_dir(dir: &Path, is_user: bool, out: &mut HashMap<String, SchemaEntry>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !fname.ends_with(".schema.yaml") || !path.is_file() {
            continue;
        }
        let fallback_id = fname.trim_end_matches(".schema.yaml").to_string();
        if let Some(meta) = parse_schema_file(&path, &fallback_id, is_user) {
            out.entry(meta.schema_id.clone()).or_insert(meta);
        }
    }
}

fn parse_schema_file(path: &Path, fallback_id: &str, is_user: bool) -> Option<SchemaEntry> {
    let (schema_id, raw_name) =
        read_schema_header_streaming(path)?.unwrap_or_else(|| (fallback_id.to_string(), None));

    let clean_name = raw_name
        .map(|n| strip_parentheses(&n))
        .filter(|n| !n.is_empty())
        .or_else(|| known_schema_name(&schema_id).map(String::from))
        .unwrap_or_else(|| schema_id.clone());

    Some(SchemaEntry {
        schema_id,
        display_name: clean_name,
        is_user,
    })
}

fn read_schema_header_streaming(path: &Path) -> Option<Option<(String, Option<String>)>> {
    let file = File::open(path).ok()?;
    let reader = BufReader::new(file);
    let mut block = String::new();
    let mut in_schema = false;

    for line in reader.lines().map_while(Result::ok) {
        if !in_schema {
            if line.trim_end() == "schema:" {
                in_schema = true;
                block.push_str(&line);
                block.push('\n');
            }
        } else {
            let trimmed = line.trim();
            if !trimmed.is_empty()
                && !trimmed.starts_with('#')
                && !line.starts_with(' ')
                && !line.starts_with('\t')
            {
                break;
            }
            block.push_str(&line);
            block.push('\n');
        }
    }

    if !in_schema {
        return Some(None);
    }

    let doc: Value = match serde_yaml_ng::from_str(&block) {
        Ok(d) => d,
        Err(_) => return Some(None),
    };
    let Some(map) = doc.get("schema").and_then(Value::as_mapping) else {
        return Some(None);
    };
    let Some(id) = map
        .get("schema_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return Some(None);
    };
    let name = map
        .get("name")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string());
    Some(Some((id, name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_missing_preferred_ghost_schemas_and_keeps_real_ones_ordered() {
        let tmp = std::env::temp_dir().join("rime_desktop_schema_filter_test");
        let _ = fs::remove_dir_all(&tmp);
        let user_dir = tmp.join("user");
        let shared_dir = tmp.join("shared");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&shared_dir).unwrap();

        fs::write(
            shared_dir.join("stroke.schema.yaml"),
            "schema:\n  schema_id: stroke\n  name: 五笔画\n",
        )
        .unwrap();
        fs::write(
            user_dir.join("double_pinyin_flypy.schema.yaml"),
            "schema:\n  schema_id: double_pinyin_flypy\n  name: 小鹤双拼\n",
        )
        .unwrap();

        let preferred = vec![
            "luna_pinyin".to_string(),
            "bopomofo".to_string(),
            "stroke".to_string(),
        ];
        let scanned = scan_schemas(&user_dir, std::slice::from_ref(&shared_dir), &preferred);
        let ids: Vec<&str> = scanned.iter().map(|s| s.schema_id.as_str()).collect();
        assert_eq!(ids, vec!["stroke", "double_pinyin_flypy"]);
        assert!(!schema_file_exists(&user_dir, &[shared_dir], "luna_pinyin"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
