use crate::core::packages::manifest::normalize_rel_path;
use crate::core::packages::plum2::plum_glob_matches;
use crate::core::patch::RecipePatchOp;
use serde_yaml_ng::{Mapping, Value};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadFileSpec {
    pub local_path: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPattern {
    pub src_pattern: String,
    pub dest_override: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PatchFileSpec {
    pub target_file: String,
    pub ops: Vec<RecipePatchOp>,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedRecipe {
    pub rx: String,
    pub description: String,
    pub default_args: Vec<(String, String)>,
    pub download_files: Vec<DownloadFileSpec>,
    pub install_files: Vec<InstallPattern>,
    pub patch_files: Vec<PatchFileSpec>,
}

/// Expands `${var:-default}`, `${var-default}`, and `${var}` placeholders in `text`.
pub fn expand_recipe_vars(text: &str, vars: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find('}') {
            let expr = &after[..end];
            let expanded = if let Some((name, default)) = expr.split_once(":-") {
                vars.get(name.trim())
                    .filter(|v| !v.is_empty())
                    .cloned()
                    .unwrap_or_else(|| default.to_string())
            } else if let Some((name, default)) = expr.split_once('-') {
                vars.get(name.trim())
                    .cloned()
                    .unwrap_or_else(|| default.to_string())
            } else {
                vars.get(expr.trim()).cloned().unwrap_or_default()
            };
            out.push_str(&expanded);
            rest = &after[end + 1..];
        } else {
            out.push_str("${");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn expand_yaml_value(val: &Value, vars: &HashMap<String, String>) -> Value {
    match val {
        Value::String(s) => Value::String(expand_recipe_vars(s, vars)),
        Value::Sequence(seq) => {
            Value::Sequence(seq.iter().map(|v| expand_yaml_value(v, vars)).collect())
        }
        Value::Mapping(map) => {
            let mut out = Mapping::new();
            for (k, v) in map {
                out.insert(expand_yaml_value(k, vars), expand_yaml_value(v, vars));
            }
            Value::Mapping(out)
        }
        other => other.clone(),
    }
}

/// Locates the recipe YAML file inside an extracted repository staging root.
pub fn find_recipe_file(staging_root: &Path, recipe_path: Option<&str>) -> Option<PathBuf> {
    if let Some(raw_path) = recipe_path {
        let clean = normalize_rel_path(raw_path).ok()?;
        let candidates = [
            clean.clone(),
            format!("{clean}.recipe.yaml"),
            format!("{clean}.yaml"),
            format!("recipes/{clean}.recipe.yaml"),
            format!("recipes/{clean}.yaml"),
            format!("others/recipes/{clean}.recipe.yaml"),
            format!("others/recipes/{clean}.yaml"),
        ];
        for cand in candidates {
            let p = staging_root.join(&cand);
            if p.is_file() {
                return Some(p);
            }
        }
        return None;
    }

    for default_cand in ["recipe.yaml", "others/recipes/full.recipe.yaml"] {
        let p = staging_root.join(default_cand);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn parse_string_entries(val: &Value) -> Vec<String> {
    match val {
        Value::String(s) => s.split_whitespace().map(str::to_string).collect(),
        Value::Sequence(seq) => seq
            .iter()
            .filter_map(Value::as_str)
            .flat_map(|s| s.split_whitespace())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// Parses a `plum` `recipe.yaml` / `*.recipe.yaml` document and applies user arguments.
pub fn parse_recipe_yaml(
    raw: &str,
    user_args: &[(String, String)],
) -> Result<ParsedRecipe, String> {
    let doc: Value =
        serde_yaml_ng::from_str(raw).map_err(|e| format!("解析配方 YAML 失败：{e}"))?;

    let mut vars: HashMap<String, String> = HashMap::new();
    let mut parsed = ParsedRecipe::default();

    if let Some(recipe_map) = doc.get("recipe").and_then(Value::as_mapping) {
        if let Some(rx) = recipe_map
            .get(Value::String("Rx".into()))
            .and_then(Value::as_str)
        {
            parsed.rx = rx.trim().to_string();
        }
        if let Some(desc) = recipe_map
            .get(Value::String("description".into()))
            .and_then(Value::as_str)
        {
            parsed.description = desc.trim().to_string();
        }
        if let Some(args_val) = recipe_map.get(Value::String("args".into())) {
            for item in parse_string_entries(args_val) {
                if let Some((k, v)) = item.split_once('=') {
                    let k = k.trim().to_string();
                    let v = v.trim().to_string();
                    vars.insert(k.clone(), v.clone());
                    parsed.default_args.push((k, v));
                }
            }
        }
    }

    for (k, v) in user_args {
        vars.insert(k.clone(), v.clone());
    }

    if let Some(dl_val) = doc.get("download_files") {
        for raw_entry in parse_string_entries(dl_val) {
            let expanded = expand_recipe_vars(&raw_entry, &vars);
            let (local_raw, url) = if let Some((local, remote)) = expanded.split_once("::") {
                (local.trim().to_string(), remote.trim().to_string())
            } else {
                let fname = expanded
                    .rsplit('/')
                    .next()
                    .unwrap_or("")
                    .split('?')
                    .next()
                    .unwrap_or("")
                    .to_string();
                (fname, expanded.trim().to_string())
            };
            if url.is_empty() {
                continue;
            }
            let local_path = normalize_rel_path(&local_raw)?;
            parsed
                .download_files
                .push(DownloadFileSpec { local_path, url });
        }
    }

    if let Some(inst_val) = doc.get("install_files") {
        for raw_entry in parse_string_entries(inst_val) {
            let expanded = expand_recipe_vars(&raw_entry, &vars);
            if let Some((dest, src)) = expanded.split_once("::") {
                let dest_clean = normalize_rel_path(dest)?;
                let src_clean = normalize_rel_path(src)?;
                parsed.install_files.push(InstallPattern {
                    src_pattern: src_clean,
                    dest_override: Some(dest_clean),
                });
            } else {
                let src_clean = normalize_rel_path(&expanded)?;
                parsed.install_files.push(InstallPattern {
                    src_pattern: src_clean,
                    dest_override: None,
                });
            }
        }
    }

    if let Some(patch_map) = doc.get("patch_files").and_then(Value::as_mapping) {
        for (target_k, spec_v) in patch_map {
            let Some(target_raw) = target_k.as_str() else {
                continue;
            };
            let target_file = normalize_rel_path(&expand_recipe_vars(target_raw, &vars))?;
            let expanded_v = expand_yaml_value(spec_v, &vars);
            let ops = parse_patch_ops(&expanded_v);
            if !ops.is_empty() {
                parsed.patch_files.push(PatchFileSpec { target_file, ops });
            }
        }
    }

    Ok(parsed)
}

fn parse_patch_ops(val: &Value) -> Vec<RecipePatchOp> {
    let mut ops = Vec::new();
    match val {
        Value::Mapping(map) => {
            collect_mapping_patch_ops(map, &mut ops);
        }
        Value::Sequence(seq) => {
            for item in seq {
                if let Some(map) = item.as_mapping() {
                    if let Some(patch_plus) = map
                        .get(Value::String("patch/+".into()))
                        .or_else(|| map.get(Value::String("patch".into())))
                        .and_then(Value::as_mapping)
                    {
                        collect_mapping_patch_ops(patch_plus, &mut ops);
                    } else {
                        collect_mapping_patch_ops(map, &mut ops);
                    }
                }
            }
        }
        _ => {}
    }
    ops
}

fn collect_mapping_patch_ops(map: &Mapping, ops: &mut Vec<RecipePatchOp>) {
    for (k, v) in map {
        let Some(raw_key) = k.as_str() else {
            continue;
        };
        let key = raw_key
            .strip_prefix("patch/")
            .unwrap_or(raw_key)
            .to_string();

        if key.ends_with("/@next") || key.ends_with("/+") {
            if let Some(seq) = v.as_sequence() {
                ops.push(RecipePatchOp::AppendListItems {
                    path: key,
                    items: seq.clone(),
                });
            } else {
                ops.push(RecipePatchOp::AppendListItem {
                    path: key,
                    item: v.clone(),
                });
            }
        } else {
            ops.push(RecipePatchOp::SetKey {
                key,
                value: v.clone(),
            });
        }
    }
}

fn collect_dir_files_recursive(
    canonical_root: &Path,
    dir: &Path,
    out: &mut Vec<(PathBuf, String)>,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("读取目录 {} 失败：{e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let fname = entry.file_name();
        let fname_str = fname.to_string_lossy();
        if meta.is_dir() {
            if fname_str == ".git" {
                continue;
            }
            collect_dir_files_recursive(canonical_root, &path, out)?;
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let Ok(canonical_entry) = path.canonicalize() else {
            continue;
        };
        let Ok(rel) = canonical_entry.strip_prefix(canonical_root) else {
            continue;
        };
        let Ok(rel_str) = normalize_rel_path(&rel.to_string_lossy()) else {
            continue;
        };
        out.push((canonical_entry, rel_str));
    }
    Ok(())
}

/// Expands `install_files` glob patterns relative to `staging_root`, returning
/// deduplicated `(source_file_path, normalized_relative_dest_path)` pairs.
pub fn resolve_install_files(
    staging_root: &Path,
    patterns: &[InstallPattern],
) -> Result<Vec<(PathBuf, String)>, String> {
    let canonical_root = staging_root
        .canonicalize()
        .map_err(|e| format!("无法访问临时目录 {}：{e}", staging_root.display()))?;

    let mut all_files = Vec::new();
    collect_dir_files_recursive(&canonical_root, &canonical_root, &mut all_files)?;

    let mut out: BTreeMap<String, PathBuf> = BTreeMap::new();

    for pat in patterns {
        let has_wildcard = pat.src_pattern.contains('*')
            || pat.src_pattern.contains('?')
            || pat.src_pattern.contains('[');
        for (src_path, rel_str) in &all_files {
            if is_ignored_recipe_control_file(rel_str) {
                continue;
            }
            let matched = if has_wildcard {
                plum_glob_matches(&pat.src_pattern, rel_str)
            } else {
                rel_str == &pat.src_pattern
                    || rel_str
                        .strip_prefix(&pat.src_pattern)
                        .is_some_and(|rest| rest.starts_with('/'))
            };
            if !matched {
                continue;
            }
            let dest_rel = if let Some(override_dest) = &pat.dest_override {
                if has_wildcard {
                    let fname = Path::new(rel_str)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(rel_str);
                    normalize_rel_path(&format!("{override_dest}/{fname}"))?
                } else if rel_str == &pat.src_pattern {
                    override_dest.clone()
                } else {
                    let sub = rel_str
                        .strip_prefix(&pat.src_pattern)
                        .unwrap_or("")
                        .trim_start_matches('/');
                    normalize_rel_path(&format!("{override_dest}/{sub}"))?
                }
            } else {
                rel_str.clone()
            };
            out.insert(dest_rel, src_path.clone());
        }
    }

    Ok(out.into_iter().map(|(dest, src)| (src, dest)).collect())
}

/// Fallback file collector for repositories without a `recipe.yaml` (e.g. simple official schemas).
pub fn fallback_scan_rime_files(staging_root: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    let canonical_root = staging_root
        .canonicalize()
        .map_err(|e| format!("无法访问临时目录 {}：{e}", staging_root.display()))?;
    let mut out: BTreeMap<String, PathBuf> = BTreeMap::new();
    collect_fallback_dir(&canonical_root, &canonical_root, 0, &mut out)?;
    Ok(out.into_iter().map(|(dest, src)| (src, dest)).collect())
}

fn is_allowed_fallback_subdir_file(fname_lower: &str) -> bool {
    if fname_lower == "makefile"
        || fname_lower == "cmakelists.txt"
        || fname_lower.starts_with("readme")
        || fname_lower.starts_with("license")
    {
        return false;
    }
    fname_lower.ends_with(".yaml")
        || fname_lower.ends_with(".txt")
        || fname_lower.ends_with(".gram")
        || fname_lower.ends_with(".lua")
        || fname_lower.ends_with(".json")
        || fname_lower.ends_with(".ocd")
        || fname_lower.ends_with(".ocd2")
}

fn collect_fallback_dir(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut BTreeMap<String, PathBuf>,
) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|e| format!("读取解压目录 {} 失败：{e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let fname = entry.file_name();
        let fname = fname.to_string_lossy();
        if meta.is_dir() {
            if (depth == 0
                && matches!(
                    fname.as_ref(),
                    "cn_dicts" | "en_dicts" | "dicts" | "opencc" | "lua" | "build"
                ))
                || (depth > 0 && !fname.starts_with('.'))
            {
                collect_fallback_dir(root, &path, depth + 1, out)?;
            }
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_str = normalize_rel_path(&rel.to_string_lossy())?;
        if is_ignored_repo_metadata(&rel_str) {
            continue;
        }
        let fname_lower = fname.to_lowercase();
        let include = if depth > 0 {
            is_allowed_fallback_subdir_file(&fname_lower)
        } else {
            fname_lower.ends_with(".yaml")
                || (fname_lower.ends_with(".txt") && fname_lower != "cmakelists.txt")
                || fname_lower.ends_with(".gram")
        };
        if include {
            out.insert(rel_str, path);
        }
    }
    Ok(())
}

fn is_ignored_recipe_control_file(rel_path: &str) -> bool {
    let lower = rel_path.to_lowercase();
    let fname = Path::new(&lower)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&lower);
    lower == ".git"
        || lower.starts_with(".git/")
        || fname == "recipe.yaml"
        || fname.ends_with(".recipe.yaml")
        || fname == "recipe.toml"
        || fname.ends_with(".recipe.toml")
        || fname == "catalog.toml"
}

fn is_ignored_repo_metadata(rel_path: &str) -> bool {
    let lower = rel_path.to_lowercase();
    let fname = Path::new(&lower)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&lower);
    is_ignored_recipe_control_file(rel_path)
        || lower.starts_with(".github/")
        || lower.starts_with("docs/")
        || lower.starts_with("others/")
        || fname.starts_with("readme")
        || fname.starts_with("license")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_architecture_doc_recipe_format() {
        let yaml = r#"
recipe:
  Rx: all
  args:
    - schema=rime_ice
  description: Full schema and dictionary bundle
install_files: >-
  cn_dicts/*.*
  rime_ice.schema.yaml
  default.yaml
patch_files:
  default.custom.yaml:
    schema_list/@next:
      schema: rime_ice
"#;
        let parsed = parse_recipe_yaml(yaml, &[]).unwrap();
        assert_eq!(parsed.rx, "all");
        assert_eq!(parsed.install_files.len(), 3);
        assert_eq!(parsed.install_files[0].src_pattern, "cn_dicts/*.*");
        assert_eq!(parsed.patch_files.len(), 1);
        assert_eq!(parsed.patch_files[0].target_file, "default.custom.yaml");
        assert!(matches!(
            &parsed.patch_files[0].ops[0],
            RecipePatchOp::AppendListItem { path, .. } if path == "schema_list/@next"
        ));
    }

    #[test]
    fn parses_plum_vars_download_files_and_patch_plus() {
        let yaml = r#"
recipe:
  Rx: others/recipes/grammar
  args:
    - schema=rime_ice
download_files:
  - wanxiang-lts-zh-hans.gram::https://github.com/amzxyz/RIME-LMDG/releases/download/LTS/wanxiang-lts-zh-hans.gram
install_files:
  - wanxiang-lts-zh-hans.gram
patch_files:
  ${schema:-rime_ice}.custom.yaml:
    - patch/+:
        grammar:
          language: wanxiang-lts-zh-hans
        translator/contextual_suggestions: false
"#;
        let args = vec![("schema".to_string(), "double_pinyin_flypy".to_string())];
        let parsed = parse_recipe_yaml(yaml, &args).unwrap();
        assert_eq!(parsed.download_files.len(), 1);
        assert_eq!(
            parsed.download_files[0].local_path,
            "wanxiang-lts-zh-hans.gram"
        );
        assert_eq!(parsed.patch_files.len(), 1);
        assert_eq!(
            parsed.patch_files[0].target_file,
            "double_pinyin_flypy.custom.yaml"
        );
        assert_eq!(parsed.patch_files[0].ops.len(), 2);
    }

    #[test]
    fn resolves_globs_and_fallback_files() {
        let tmp = std::env::temp_dir().join("rime_desktop_parser_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("cn_dicts")).unwrap();
        fs::create_dir_all(tmp.join("others/recipes")).unwrap();
        fs::write(
            tmp.join("rime_ice.schema.yaml"),
            "schema:\n  schema_id: rime_ice\n",
        )
        .unwrap();
        fs::write(tmp.join("cn_dicts/base.dict.yaml"), "test").unwrap();
        fs::write(tmp.join("recipe.yaml"), "recipe:\n  Rx: all\n").unwrap();
        fs::write(tmp.join("README.md"), "ignore").unwrap();

        let matched = resolve_install_files(
            &tmp,
            &[
                InstallPattern {
                    src_pattern: "cn_dicts/*.*".into(),
                    dest_override: None,
                },
                InstallPattern {
                    src_pattern: "rime_ice.schema.yaml".into(),
                    dest_override: None,
                },
            ],
        )
        .unwrap();
        let dests: Vec<&str> = matched.iter().map(|(_, d)| d.as_str()).collect();
        assert_eq!(
            dests,
            vec!["cn_dicts/base.dict.yaml", "rime_ice.schema.yaml"]
        );

        let fallback = fallback_scan_rime_files(&tmp).unwrap();
        let fb_dests: Vec<&str> = fallback.iter().map(|(_, d)| d.as_str()).collect();
        assert_eq!(
            fb_dests,
            vec!["cn_dicts/base.dict.yaml", "rime_ice.schema.yaml"]
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn finds_recipes_dir_and_filters_dev_files_in_fallback() {
        let tmp = std::env::temp_dir().join("rime_desktop_parser_plum_fix_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("recipes")).unwrap();
        fs::create_dir_all(tmp.join("dicts")).unwrap();
        fs::create_dir_all(tmp.join("others/assets")).unwrap();
        fs::write(
            tmp.join("recipes/full.yaml"),
            "recipe:\n  Rx: recipes/full\n",
        )
        .unwrap();
        fs::write(tmp.join("dicts/Makefile"), "all:\n").unwrap();
        fs::write(tmp.join("dicts/sync.py"), "print(1)\n").unwrap();
        fs::write(tmp.join("dicts/recipe.toml"), "[recipe]\n").unwrap();
        fs::write(tmp.join("dicts/good.dict.yaml"), "name: good\n").unwrap();
        fs::write(tmp.join("others/assets/keep.txt"), "ok").unwrap();

        assert!(find_recipe_file(&tmp, Some("full")).is_some());

        let fallback = fallback_scan_rime_files(&tmp).unwrap();
        let fb_dests: Vec<&str> = fallback.iter().map(|(_, d)| d.as_str()).collect();
        assert_eq!(fb_dests, vec!["dicts/good.dict.yaml"]);

        let explicit = resolve_install_files(
            &tmp,
            &[InstallPattern {
                src_pattern: "others/assets/*".into(),
                dest_override: None,
            }],
        )
        .unwrap();
        assert_eq!(explicit.len(), 1);
        assert_eq!(explicit[0].1, "others/assets/keep.txt");

        let _ = fs::remove_dir_all(&tmp);
    }
}
