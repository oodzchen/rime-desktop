use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml_ng::{Number, Value};

use crate::core::advanced::discovery::{resolve_readable_file, scan_opencc_json_files};
use crate::core::advanced::flatten::{
    flatten_yaml_value, format_flow_yaml, format_scalar_string_for_input, yaml_key_to_string,
};
use crate::core::advanced::i18n::{make_unique_zh_label, section_zh_for_key, yaml_key_to_zh_label};
use crate::core::advanced::{
    AdvancedFieldItem, AdvancedFileEntry, AdvancedSaveTarget, FieldControl, FieldOption,
};
use crate::core::config::{ASCII_SWITCH_OPTION_SPECS, CAPS_LOCK_OPTION_SPECS, IBUS_COLOR_SCHEMES};
use crate::core::schema::SchemaEntry;
use crate::core::types::RimeProfile;
use crate::core::yaml_io::parse_rime_yaml_lenient;

/// Context extracted from sibling Rime configs to populate dynamic dropdowns (schemes, switches, OpenCC).
struct FieldContext {
    switch_states: HashMap<usize, Vec<String>>,
    color_schemes: Vec<(String, String)>,
    is_ibus_file: bool,
    opencc_files: Vec<String>,
    schemas: Vec<(String, String)>,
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

fn parse_yaml_doc_with_fallback(path: &Path, filename: &str) -> Result<Value, String> {
    let raw =
        fs::read_to_string(path).map_err(|err| format!("读取 {} 失败：{err}", path.display()))?;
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
            if let Some((path, _)) = resolve_readable_file(profile, &sibling_schema)
                && let Ok(sib_doc) = parse_yaml_doc_with_fallback(&path, &sibling_schema)
            {
                switch_states = extract_switch_states(&sib_doc);
            }
        }
        if color_schemes.is_empty() {
            let sibling_cfg = format!("{stem}.yaml");
            if let Some((path, _)) = resolve_readable_file(profile, &sibling_cfg)
                && let Ok(sib_doc) = parse_yaml_doc_with_fallback(&path, &sibling_cfg)
            {
                color_schemes = extract_color_schemes(&sib_doc);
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
    let Some(Value::Sequence(seq)) = root_map.get("switches") else {
        return out;
    };

    for (idx, item) in seq.iter().enumerate() {
        let Some(m) = item.as_mapping() else {
            continue;
        };
        let labels_val = m.get("states").or_else(|| m.get("options"));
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
    let Some(Value::Mapping(schemes)) = root_map.get("preset_color_schemes") else {
        return out;
    };
    for (k, v) in schemes {
        let id = yaml_key_to_string(k);
        if id.is_empty() {
            continue;
        }
        let name = v
            .as_mapping()
            .and_then(|m| m.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        out.push((id, name));
    }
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
                map.get("patch").unwrap_or(&doc)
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

fn str_options(pairs: &[(&str, &str)]) -> Vec<FieldOption> {
    pairs
        .iter()
        .map(|&(code, label)| FieldOption {
            value: Value::String(code.to_string()),
            label_zh: label.to_string(),
        })
        .collect()
}

fn code_labeled_options(pairs: &[(&str, &str)]) -> Vec<FieldOption> {
    pairs
        .iter()
        .map(|&(code, label)| FieldOption {
            value: Value::String(code.to_string()),
            label_zh: format!("{label} ({code})"),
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
        "translator/spelling_hints"
        | "translator/max_phrase_length"
        | "speller/max_code_length" => (0, 20),
        "style/font_point" | "style/label_font_point" | "style/comment_font_point" => (6, 72),
        "long_word_filter/count" | "long_word_filter/idx" | "reduce_english_filter/idx" => (0, 50),
        "show_notifications_time" => (0, 10000),
        "style/candidate_abbreviate_length" => (0, 200),
        _ => return None,
    })
}

fn opencc_options(discovered: &[String]) -> Vec<FieldOption> {
    const BUILTIN_OPENCC: &[(&str, &str)] = &[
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
    for &(file, label) in BUILTIN_OPENCC {
        seen.insert(file.to_string());
        opts.push(FieldOption {
            value: Value::String(file.to_string()),
            label_zh: label.to_string(),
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

struct EnumControlSpec {
    prefer_radio_for_two: bool,
    pairs: &'static [(&'static str, &'static str)],
}

const fn enum_spec(
    prefer_radio_for_two: bool,
    pairs: &'static [(&'static str, &'static str)],
) -> EnumControlSpec {
    EnumControlSpec {
        prefer_radio_for_two,
        pairs,
    }
}

fn static_enum_spec_for_key(yaml_key: &str, val: &Value) -> Option<EnumControlSpec> {
    Some(match yaml_key {
        "show_notifications_when" => enum_spec(
            false,
            &[
                ("appropriate", "适时通知 (appropriate)"),
                ("always", "总是通知 (always)"),
                ("never", "从不通知 (never)"),
            ],
        ),
        "keyboard_layout" => enum_spec(
            false,
            &[
                ("last", "沿用上次英文键盘布局 (last)"),
                ("default", "强制美式键盘 US/ABC (default)"),
                ("_custom_", "自定义键盘布局 (_custom_)"),
            ],
        ),
        "punctuator/digit_separator_action" => enum_spec(
            true,
            &[("commit", "直接上屏 (commit)"), ("", "不触发直出（留空）")],
        ),
        "speller/auto_clear" => enum_spec(
            false,
            &[
                ("none", "不自动清空 (none)"),
                ("manual", "手动清空 (manual)"),
                ("auto", "自动清空错码 (auto)"),
                ("max_length", "达最大码长时清空 (max_length)"),
            ],
        ),
        "db_class" => enum_spec(
            false,
            &[
                ("tabledb", "纯文本表数据库 · 支持调频 (tabledb)"),
                ("stabledb", "静态只读文本表 · 不调频 (stabledb)"),
                ("userdb", "默认用户二进制库 (userdb)"),
                ("leveldb", "LevelDB 用户库 (leveldb)"),
            ],
        ),
        "punctuator/import_preset" => enum_spec(
            false,
            &[
                ("default", "默认标点 (default)"),
                ("symbols", "含特殊符号表 (symbols)"),
                ("alternative", "备选标点 (alternative)"),
            ],
        ),
        "key_binder/import_preset" | "recognizer/import_preset" => {
            enum_spec(false, &[("default", "全局默认预设 (default)")])
        }
        "reduce_english_filter/mode" => enum_spec(
            false,
            &[
                ("all", "全部英文词降权 (all)"),
                ("custom", "仅列表词条降权 (custom)"),
                ("none", "禁用降权 (none)"),
            ],
        ),
        "style/candidate_list_layout" => enum_spec(
            true,
            &[
                ("stacked", "竖排堆叠 (stacked)"),
                ("linear", "横排线性 (linear)"),
            ],
        ),
        "style/text_orientation" => enum_spec(
            true,
            &[
                ("horizontal", "横向文字 (horizontal)"),
                ("vertical", "竖向文字 (vertical)"),
            ],
        ),
        "style/preedit_type" => enum_spec(
            false,
            &[
                ("composition", "显示原始编码 (composition)"),
                ("preview", "预览当前选中候选 (preview)"),
                ("preview_all", "预览全部候选 (preview_all)"),
            ],
        ),
        "style/preedit_style" => enum_spec(
            true,
            &[
                ("composition", "显示原始编码 (composition)"),
                ("preview", "预览转换后文字 (preview)"),
            ],
        ),
        "style/cursor_type" => enum_spec(
            true,
            &[
                ("insert", "光标位于插入点 (insert)"),
                ("select", "光标位于待转换文本开头 (select)"),
            ],
        ),
        "style/antialias_mode" => enum_spec(
            false,
            &[
                ("default", "系统默认 (default)"),
                ("force_dword", "强制 ClearType/DWORD (force_dword)"),
                ("cleartype", "ClearType 次像素平滑 (cleartype)"),
                ("grayscale", "灰度平滑 (grayscale)"),
                ("aliased", "禁用抗锯齿 (aliased)"),
            ],
        ),
        "style/hover_type" => enum_spec(
            false,
            &[
                ("none", "无动作 (none)"),
                ("hilite", "悬停选中候选 (hilite)"),
                ("semi_hilite", "悬停高亮预览 (semi_hilite)"),
            ],
        ),
        "style/layout/align_type" => enum_spec(
            false,
            &[
                ("top", "顶部对齐 (top)"),
                ("center", "居中对齐 (center)"),
                ("bottom", "底部对齐 (bottom)"),
            ],
        ),
        "style/color_space" => enum_spec(
            true,
            &[
                ("srgb", "标准 sRGB (srgb)"),
                ("display_p3", "广色域 Display P3 (display_p3)"),
            ],
        ),
        "color_format" => enum_spec(
            false,
            &[
                ("abgr", "ABGR 默认 (abgr)"),
                ("argb", "ARGB (argb)"),
                ("rgba", "RGBA (rgba)"),
            ],
        ),
        _ if yaml_key.ends_with("/db_class") => enum_spec(
            false,
            &[
                ("tabledb", "纯文本表数据库 · 支持调频 (tabledb)"),
                ("stabledb", "静态只读文本表 · 不调频 (stabledb)"),
                ("userdb", "默认用户二进制库 (userdb)"),
                ("leveldb", "LevelDB 用户库 (leveldb)"),
            ],
        ),
        _ if yaml_key.ends_with("/color_format") => enum_spec(
            false,
            &[
                ("abgr", "ABGR 默认 (abgr)"),
                ("argb", "ARGB (argb)"),
                ("rgba", "RGBA (rgba)"),
            ],
        ),
        _ if matches!(
            yaml_key,
            "traditionalize/tips"
                | "traditionalization/tips"
                | "simplification/tips"
                | "emoji/tips"
                | "emoji_suggestion/tips"
        ) || (yaml_key.ends_with("/tips")
            && matches!(val.as_str(), Some("none" | "char" | "all"))) =>
        {
            enum_spec(
                false,
                &[
                    ("none", "不显示转换提示 (none)"),
                    ("char", "仅单字显示提示 (char)"),
                    ("all", "全部候选显示提示 (all)"),
                ],
            )
        }
        _ => return None,
    })
}

fn build_field_control(yaml_key: &str, val: &Value, ctx: &FieldContext) -> FieldControl {
    // 1. Official Rime multi-option & documented enum keys (checked before generic bool/int/text).
    if yaml_key == "ascii_composer/switch_key/Caps_Lock" {
        return make_choice_control(code_labeled_options(CAPS_LOCK_OPTION_SPECS), val, false);
    }

    if matches!(
        yaml_key,
        "ascii_composer/switch_key/Shift_L"
            | "ascii_composer/switch_key/Shift_R"
            | "ascii_composer/switch_key/Control_L"
            | "ascii_composer/switch_key/Control_R"
            | "ascii_composer/switch_key/Eisu_toggle"
    ) {
        return make_choice_control(code_labeled_options(ASCII_SWITCH_OPTION_SPECS), val, false);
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

    if yaml_key == "opencc_config" || yaml_key.ends_with("/opencc_config") {
        return make_choice_control(opencc_options(&ctx.opencc_files), val, false);
    }

    if let Some(spec) = static_enum_spec_for_key(yaml_key, val) {
        return make_choice_control(str_options(spec.pairs), val, spec.prefer_radio_for_two);
    }

    if yaml_key == "style/color_scheme" || yaml_key == "style/color_scheme_dark" {
        if ctx.is_ibus_file {
            let opts: Vec<FieldOption> = IBUS_COLOR_SCHEMES
                .iter()
                .map(|&(id, label)| {
                    if id.is_empty() {
                        FieldOption {
                            value: Value::Null,
                            label_zh: "系统默认无高亮 (~)".to_string(),
                        }
                    } else {
                        FieldOption {
                            value: Value::String(id.to_string()),
                            label_zh: label.to_string(),
                        }
                    }
                })
                .collect();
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
        if let Some(states) = ctx.switch_states.get(&switch_idx)
            && states.len() >= 2
        {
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
    if let Some((min, max)) = int_bounds_for_key(yaml_key)
        && let Some(n) = val.as_i64()
        && let Ok(n32) = i32::try_from(n)
        && (min..=max).contains(&n32)
    {
        return FieldControl::Int {
            value: n32,
            min,
            max,
        };
    }

    // 4. Fallback raw/scalar text editor.
    let is_complex_yaml = matches!(
        val,
        Value::Sequence(_) | Value::Mapping(_) | Value::Tagged(_)
    );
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
