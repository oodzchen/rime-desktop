use crate::core::packages::manifest::normalize_rel_path;
use crate::core::packages::parser::PatchFileSpec;
use crate::core::patch::RecipePatchOp;
use crate::core::yaml_io::parse_rime_yaml_lenient;
use serde_yaml_ng::Value as YamlValue;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use toml::Value as TomlValue;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParamSpec {
    pub required: bool,
    pub default: Option<String>,
    pub values: Vec<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstallRules {
    pub source: Vec<String>,
    pub assets: Vec<String>,
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencySpec {
    Short(String),
    Detailed {
        recipe: String,
        params: HashMap<String, String>,
    },
}

impl DependencySpec {
    pub fn recipe_ref(&self) -> &str {
        match self {
            DependencySpec::Short(s) => s,
            DependencySpec::Detailed { recipe, .. } => recipe,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchStepSpec {
    pub config: String,
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecipeStep {
    ShortRecipe(String),
    CallRecipe {
        recipe: String,
        params: HashMap<String, String>,
    },
    AddSchemas {
        add: Vec<String>,
    },
    Patch {
        patch: PatchStepSpec,
    },
    SelectSchema {
        select: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecipeHeader {
    pub id: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub source: Option<String>,
    pub build: Option<String>,
    pub catalogs: Vec<String>,
    pub dependencies: Vec<DependencySpec>,
    pub steps: Vec<RecipeStep>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecipeTomlDoc {
    pub recipe: RecipeHeader,
    pub install: Option<InstallRules>,
    pub params: Vec<(String, ParamSpec)>,
    pub steps: Vec<RecipeStep>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogRecipeDef {
    pub id: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub source: Option<String>,
    pub catalogs: Vec<String>,
    pub dependencies: Vec<DependencySpec>,
    pub provides: Vec<String>,
    pub install: Option<InstallRules>,
    pub params: Vec<(String, ParamSpec)>,
    pub steps: Vec<RecipeStep>,
}

impl CatalogRecipeDef {
    /// Returns `true` if this entry is only an internal branch/source alias
    /// (e.g. `moran-hant` -> `rimeinn/rime-moran@trad` with no name/deps/steps/install).
    pub fn is_pure_source_alias(&self) -> bool {
        self.source.is_some()
            && self.name.is_none()
            && self.description.is_none()
            && self.dependencies.is_empty()
            && self.install.is_none()
            && self.steps.is_empty()
            && self.params.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogTomlDoc {
    pub includes: Vec<String>,
    pub recipes: Vec<CatalogRecipeDef>,
}

fn toml_string_vec(val: Option<&TomlValue>) -> Vec<String> {
    match val.and_then(TomlValue::as_array) {
        Some(arr) => arr
            .iter()
            .filter_map(TomlValue::as_str)
            .map(str::to_string)
            .collect(),
        None => Vec::new(),
    }
}

fn parse_string_map(table: &toml::map::Map<String, TomlValue>) -> HashMap<String, String> {
    table
        .iter()
        .filter_map(|(k, v)| match v {
            TomlValue::String(s) => Some((k.clone(), s.clone())),
            TomlValue::Integer(i) => Some((k.clone(), i.to_string())),
            TomlValue::Boolean(b) => Some((k.clone(), b.to_string())),
            TomlValue::Float(f) => Some((k.clone(), f.to_string())),
            _ => None,
        })
        .collect()
}

fn parse_install_rules(val: &TomlValue) -> Result<InstallRules, String> {
    let table = val
        .as_table()
        .ok_or_else(|| "[install] 必须是 TOML 表".to_string())?;
    Ok(InstallRules {
        source: toml_string_vec(table.get("source")),
        assets: toml_string_vec(table.get("assets")),
        exclude: toml_string_vec(table.get("exclude")),
    })
}

fn parse_params_list(val: Option<&TomlValue>) -> Result<Vec<(String, ParamSpec)>, String> {
    let Some(val) = val else {
        return Ok(Vec::new());
    };
    let table = val
        .as_table()
        .ok_or_else(|| "[params] 必须是 TOML 表".to_string())?;
    let mut out = Vec::with_capacity(table.len());
    for (name, spec_val) in table {
        let spec_tbl = spec_val
            .as_table()
            .ok_or_else(|| format!("参数 `{name}` 的定义必须是 TOML 表"))?;
        let required = spec_tbl
            .get("required")
            .and_then(TomlValue::as_bool)
            .unwrap_or(false);
        let default = spec_tbl
            .get("default")
            .and_then(TomlValue::as_str)
            .map(str::to_string);
        let values = toml_string_vec(spec_tbl.get("values"));
        let description = spec_tbl
            .get("description")
            .and_then(TomlValue::as_str)
            .map(str::to_string);
        out.push((
            name.clone(),
            ParamSpec {
                required,
                default,
                values,
                description,
            },
        ));
    }
    Ok(out)
}

fn parse_dependencies(val: Option<&TomlValue>) -> Result<Vec<DependencySpec>, String> {
    let Some(val) = val else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or_else(|| "`dependencies` 必须是数组".to_string())?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        match item {
            TomlValue::String(s) => out.push(DependencySpec::Short(s.clone())),
            TomlValue::Table(tbl) => {
                let recipe = tbl
                    .get("recipe")
                    .and_then(TomlValue::as_str)
                    .ok_or_else(|| "结构化依赖条目缺少 `recipe` 字段".to_string())?
                    .to_string();
                let params = tbl
                    .get("params")
                    .and_then(TomlValue::as_table)
                    .map(parse_string_map)
                    .unwrap_or_default();
                out.push(DependencySpec::Detailed { recipe, params });
            }
            _ => return Err("`dependencies` 条目必须是字符串或表".to_string()),
        }
    }
    Ok(out)
}

fn parse_steps(val: Option<&TomlValue>) -> Result<Vec<RecipeStep>, String> {
    let Some(val) = val else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or_else(|| "`steps` 必须是数组".to_string())?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        match item {
            TomlValue::String(s) => out.push(RecipeStep::ShortRecipe(s.clone())),
            TomlValue::Table(tbl) => {
                if let Some(recipe) = tbl.get("recipe").and_then(TomlValue::as_str) {
                    let params = tbl
                        .get("params")
                        .and_then(TomlValue::as_table)
                        .map(parse_string_map)
                        .unwrap_or_default();
                    out.push(RecipeStep::CallRecipe {
                        recipe: recipe.to_string(),
                        params,
                    });
                } else if let Some(add_val) = tbl.get("add") {
                    let add = toml_string_vec(Some(add_val));
                    out.push(RecipeStep::AddSchemas { add });
                } else if let Some(patch_tbl) = tbl.get("patch").and_then(TomlValue::as_table) {
                    let config = patch_tbl
                        .get("config")
                        .and_then(TomlValue::as_str)
                        .ok_or_else(|| "patch 步骤缺少 `config` 字段".to_string())?
                        .to_string();
                    let key = patch_tbl
                        .get("key")
                        .and_then(TomlValue::as_str)
                        .ok_or_else(|| "patch 步骤缺少 `key` 字段".to_string())?
                        .to_string();
                    let value = match patch_tbl.get("value") {
                        Some(TomlValue::String(s)) => s.clone(),
                        Some(TomlValue::Integer(i)) => i.to_string(),
                        Some(TomlValue::Boolean(b)) => b.to_string(),
                        Some(TomlValue::Float(f)) => f.to_string(),
                        Some(other) => other.to_string(),
                        None => return Err("patch 步骤缺少 `value` 字段".to_string()),
                    };
                    out.push(RecipeStep::Patch {
                        patch: PatchStepSpec { config, key, value },
                    });
                } else if let Some(select) = tbl.get("select").and_then(TomlValue::as_str) {
                    out.push(RecipeStep::SelectSchema {
                        select: select.to_string(),
                    });
                } else {
                    return Err("无法识别的 `steps` 条目类型".to_string());
                }
            }
            _ => return Err("`steps` 条目必须是字符串或表".to_string()),
        }
    }
    Ok(out)
}

/// Parses a Plum 2.0 `recipe.toml` / `<name>.recipe.toml` document.
pub fn parse_recipe_toml(raw: &str) -> Result<RecipeTomlDoc, String> {
    let root: toml::Table =
        toml::from_str(raw).map_err(|e| format!("解析 recipe.toml 失败：{e}"))?;

    let mut header = RecipeHeader::default();
    if let Some(rec_tbl) = root.get("recipe").and_then(TomlValue::as_table) {
        header.id = rec_tbl
            .get("id")
            .and_then(TomlValue::as_str)
            .map(str::to_string);
        header.name = rec_tbl
            .get("name")
            .and_then(TomlValue::as_str)
            .map(str::to_string);
        header.description = rec_tbl
            .get("description")
            .and_then(TomlValue::as_str)
            .map(str::to_string);
        header.source = rec_tbl
            .get("source")
            .and_then(TomlValue::as_str)
            .map(str::to_string);
        header.build = rec_tbl
            .get("build")
            .and_then(TomlValue::as_str)
            .map(str::to_string);
        header.catalogs = toml_string_vec(rec_tbl.get("catalogs"));
        header.dependencies = parse_dependencies(rec_tbl.get("dependencies"))?;
        header.steps = parse_steps(rec_tbl.get("steps"))?;
    }

    let install = match root.get("install") {
        Some(v) => Some(parse_install_rules(v)?),
        None => None,
    };
    let params = parse_params_list(root.get("params"))?;
    let mut steps = header.steps.clone();
    steps.extend(parse_steps(root.get("steps"))?);

    Ok(RecipeTomlDoc {
        recipe: header,
        install,
        params,
        steps,
    })
}

/// Parses a Plum 2.0 `catalog.toml` document while preserving recipe and parameter order.
pub fn parse_catalog_toml(raw: &str) -> Result<CatalogTomlDoc, String> {
    let root: toml::Table =
        toml::from_str(raw).map_err(|e| format!("解析 catalog.toml 失败：{e}"))?;

    let includes = toml_string_vec(root.get("includes"));
    let mut recipes = Vec::new();

    if let Some(recipes_tbl) = root.get("recipes").and_then(TomlValue::as_table) {
        for (id, entry_val) in recipes_tbl {
            let Some(tbl) = entry_val.as_table() else {
                continue;
            };
            let install = match tbl.get("install") {
                Some(v) => Some(parse_install_rules(v)?),
                None => None,
            };
            recipes.push(CatalogRecipeDef {
                id: id.clone(),
                name: tbl
                    .get("name")
                    .and_then(TomlValue::as_str)
                    .map(str::to_string),
                description: tbl
                    .get("description")
                    .and_then(TomlValue::as_str)
                    .map(str::to_string),
                source: tbl
                    .get("source")
                    .and_then(TomlValue::as_str)
                    .map(str::to_string),
                catalogs: toml_string_vec(tbl.get("catalogs")),
                dependencies: parse_dependencies(tbl.get("dependencies"))?,
                provides: toml_string_vec(tbl.get("provides")),
                install,
                params: parse_params_list(tbl.get("params"))?,
                steps: parse_steps(tbl.get("steps"))?,
            });
        }
    }

    Ok(CatalogTomlDoc { includes, recipes })
}

/// Resolves declared `[params]` against user-provided `key=value` arguments.
pub fn resolve_params(
    defs: &[(String, ParamSpec)],
    user_args: &[(String, String)],
    strict_unknown: bool,
) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    let known: HashMap<&str, &ParamSpec> =
        defs.iter().map(|(k, spec)| (k.as_str(), spec)).collect();

    for (name, spec) in defs {
        if let Some(default) = &spec.default {
            out.insert(name.clone(), default.clone());
        }
    }

    for (k, v) in user_args {
        if strict_unknown && !defs.is_empty() && !known.contains_key(k.as_str()) {
            return Err(format!("未知的配方参数：`{k}`"));
        }
        out.insert(k.clone(), v.clone());
    }

    for (name, spec) in defs {
        match out.get(name) {
            Some(val) if !val.is_empty() => {
                if !spec.values.is_empty() && !spec.values.iter().any(|allowed| allowed == val) {
                    return Err(format!(
                        "参数 `{name}` 的值 `{val}` 无效，可选值为：{}",
                        spec.values.join("、")
                    ));
                }
            }
            _ => {
                if spec.required {
                    return Err(format!("缺少必填参数：`{name}`"));
                }
            }
        }
    }

    Ok(out)
}

fn is_param_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ('\u{4E00}'..='\u{9FFF}').contains(&ch)
}

/// Expands Plum 2.0 `{param}` placeholders without disturbing inline YAML mappings
/// such as `{ __include: foo }` or `{k: v}`.
pub fn expand_plum2_template(
    text: &str,
    params: &HashMap<String, String>,
) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('}') {
            let candidate = &after[..end];
            if !candidate.is_empty() && candidate.chars().all(is_param_ident_char) {
                let Some(val) = params.get(candidate) else {
                    return Err(format!(
                        "模板 `{text}` 引用了未定义的参数 `{{{candidate}}}`"
                    ));
                };
                out.push_str(val);
                rest = &after[end + 1..];
                continue;
            }
        }
        out.push('{');
        rest = after;
    }

    out.push_str(rest);
    Ok(out)
}

fn match_segment_glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() && p[pi] == '?' {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if pi < p.len() && p[pi] == '[' {
            if let Some((matched, next_pi)) = match_char_class(&p, pi, t[ti])
                && matched
            {
                pi = next_pi;
                ti += 1;
                continue;
            }
            if let Some(sp) = star_pi {
                pi = sp + 1;
                star_ti += 1;
                ti = star_ti;
            } else {
                return false;
            }
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn match_char_class(pattern: &[char], start: usize, ch: char) -> Option<(bool, usize)> {
    let mut i = start + 1;
    if i >= pattern.len() {
        return None;
    }
    let negated = if pattern[i] == '!' || pattern[i] == '^' {
        i += 1;
        true
    } else {
        false
    };
    let mut matched = false;
    let mut first = true;
    while i < pattern.len() && (first || pattern[i] != ']') {
        first = false;
        if i + 2 < pattern.len() && pattern[i + 1] == '-' && pattern[i + 2] != ']' {
            let lo = pattern[i];
            let hi = pattern[i + 2];
            if ch >= lo && ch <= hi {
                matched = true;
            }
            i += 3;
        } else {
            if pattern[i] == ch {
                matched = true;
            }
            i += 1;
        }
    }
    if i >= pattern.len() {
        return None;
    }
    Some((if negated { !matched } else { matched }, i + 1))
}

fn match_segments(pat_segs: &[&str], path_segs: &[&str]) -> bool {
    if pat_segs.is_empty() {
        return path_segs.is_empty();
    }
    if pat_segs[0] == "**" {
        if match_segments(&pat_segs[1..], path_segs) {
            return true;
        }
        if !path_segs.is_empty() {
            return match_segments(pat_segs, &path_segs[1..]);
        }
        return false;
    }
    if path_segs.is_empty() {
        return false;
    }
    if match_segment_glob(pat_segs[0], path_segs[0]) {
        match_segments(&pat_segs[1..], &path_segs[1..])
    } else {
        false
    }
}

/// Pure-Rust path-segment glob matcher supporting `*`, `?`, `[...]`, and recursive `**`.
pub fn plum_glob_matches(pattern: &str, rel_path: &str) -> bool {
    let pat_norm = pattern.trim().replace('\\', "/");
    let pat_norm = pat_norm.trim_start_matches("./").trim_start_matches('/');
    let path_norm = rel_path.trim().replace('\\', "/");
    let path_norm = path_norm.trim_start_matches("./").trim_start_matches('/');
    if pat_norm.is_empty() || path_norm.is_empty() {
        return false;
    }
    let pat_segs: Vec<&str> = pat_norm.split('/').filter(|s| !s.is_empty()).collect();
    let path_segs: Vec<&str> = path_norm.split('/').filter(|s| !s.is_empty()).collect();
    match_segments(&pat_segs, &path_segs)
}

/// Returns `true` when `doc` is a source-branch aggregator recipe like `rimeinn/rime-moran/main`
/// (`[install] exclude = ["**"]` with empty `source` and `assets`).
pub fn is_dev_aggregator_recipe(doc: &RecipeTomlDoc) -> bool {
    match &doc.install {
        Some(rules) => {
            rules.source.is_empty()
                && rules.assets.is_empty()
                && rules.exclude.iter().any(|e| e.trim() == "**")
        }
        None => false,
    }
}

/// Maps a Plum 2.0 `provides` identifier to its relative file path inside a Rime directory.
pub fn provides_entry_to_rel_path(item: &str) -> Option<String> {
    let trimmed = item.trim();
    if trimmed == "essay" {
        return Some("essay.txt".to_string());
    }
    let (kind, name) = trimmed.split_once(':')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    match kind.trim() {
        "schema" => Some(format!("{name}.schema.yaml")),
        "dict" => Some(format!("{name}.dict.yaml")),
        "config" => Some(format!("{name}.yaml")),
        "opencc" => Some(format!("opencc/{name}")),
        "gram" => Some(format!("{name}.gram")),
        _ => None,
    }
}

/// Converts a Plum 2.0 `[[steps]] patch = { config, key, value }` into a `PatchFileSpec`.
pub fn step_patch_to_spec(patch: &PatchStepSpec) -> Result<PatchFileSpec, String> {
    let cfg = patch.config.trim();
    let base = cfg.strip_suffix(".yaml").unwrap_or(cfg);
    let target_raw = if base.ends_with(".custom") {
        format!("{base}.yaml")
    } else {
        format!("{base}.custom.yaml")
    };
    let target_file = normalize_rel_path(&target_raw)?;
    let key = patch.key.trim().to_string();

    let op = if key == "__include" {
        RecipePatchOp::IncludePatch {
            target: patch.value.trim().to_string(),
        }
    } else {
        let parsed_val = parse_rime_yaml_lenient(&patch.value)
            .unwrap_or_else(|_| YamlValue::String(patch.value.clone()));
        if key.ends_with("/@next") || key.ends_with("/+") {
            if let Some(seq) = parsed_val.as_sequence() {
                RecipePatchOp::AppendListItems {
                    path: key,
                    items: seq.clone(),
                }
            } else {
                RecipePatchOp::AppendListItem {
                    path: key,
                    item: parsed_val,
                }
            }
        } else {
            RecipePatchOp::SetKey {
                key,
                value: parsed_val,
            }
        }
    };

    Ok(PatchFileSpec {
        target_file,
        ops: vec![op],
    })
}

fn is_always_ignored_metadata(rel_path: &str) -> bool {
    let lower = rel_path.to_lowercase();
    let fname = Path::new(&lower)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&lower);
    lower == ".git"
        || lower.starts_with(".git/")
        || fname == "recipe.toml"
        || fname.ends_with(".recipe.toml")
        || fname == "catalog.toml"
}

fn is_default_doc_txt(fname_lower: &str) -> bool {
    fname_lower.starts_with("readme")
        || fname_lower.starts_with("license")
        || fname_lower.starts_with("copying")
        || fname_lower.starts_with("authors")
        || fname_lower.starts_with("changelog")
        || fname_lower == "cmakelists.txt"
}

fn matches_plum2_default_rule(rel_path: &str) -> bool {
    if is_always_ignored_metadata(rel_path) {
        return false;
    }
    let lower = rel_path.to_lowercase();
    if !rel_path.contains('/') {
        if lower.ends_with(".yaml") {
            return !lower.ends_with(".custom.yaml")
                && !lower.ends_with(".recipe.yaml")
                && lower != "recipe.yaml";
        }
        if lower.ends_with(".txt") {
            return !is_default_doc_txt(&lower);
        }
        return lower.ends_with(".gram") || lower == "rime.lua";
    }
    let fname = Path::new(rel_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if fname.starts_with('.') {
        return false;
    }
    lower.starts_with("opencc/") || lower.starts_with("lua/")
}

fn collect_all_files_recursive(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, PathBuf)>,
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
            collect_all_files_recursive(root, &path, out)?;
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let Ok(rel_norm) = normalize_rel_path(&rel.to_string_lossy()) else {
            continue;
        };
        out.push((rel_norm, path));
    }
    Ok(())
}

/// Resolves files to install under Plum 2.0 rules (`[install]` overrides defaults completely).
pub fn resolve_plum2_install_files(
    recipe_dir: &Path,
    install: Option<&InstallRules>,
) -> Result<Vec<(PathBuf, String)>, String> {
    let canonical_root = recipe_dir
        .canonicalize()
        .map_err(|e| format!("无法访问配方目录 {}：{e}", recipe_dir.display()))?;
    let mut all_files = Vec::new();
    collect_all_files_recursive(&canonical_root, &canonical_root, &mut all_files)?;

    let mut out: BTreeMap<String, PathBuf> = BTreeMap::new();
    for (rel_path, src_path) in all_files {
        if is_always_ignored_metadata(&rel_path) {
            continue;
        }
        let included = match install {
            Some(rules) => {
                let matched_include = rules
                    .source
                    .iter()
                    .chain(rules.assets.iter())
                    .any(|pat| plum_glob_matches(pat, &rel_path));
                if !matched_include {
                    false
                } else {
                    !rules
                        .exclude
                        .iter()
                        .any(|pat| plum_glob_matches(pat, &rel_path))
                }
            }
            None => matches_plum2_default_rule(&rel_path),
        };
        if included {
            out.insert(rel_path, src_path);
        }
    }

    Ok(out.into_iter().map(|(dest, src)| (src, dest)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_recipe_toml_and_expands_templates() {
        let raw = r#"
[recipe]
id = "rime-moran"
dependencies = [
  "./common",
  { recipe = "octagram", params = { schema = "moran", variant = "{variant}" } },
]

[params]
variant = { default = "hant", values = ["hant", "hans"], description = "字形变体" }

[install]
source = ["*.yaml"]
assets = ["lua/**", "opencc/**"]
exclude = ["*.custom.yaml"]

[[steps]]
add = ["moran"]

[[steps]]
patch = { config = "moran", key = "__include", value = "grammar:/{variant}" }

[[steps]]
select = "moran"
"#;
        let doc = parse_recipe_toml(raw).unwrap();
        assert_eq!(doc.recipe.id.as_deref(), Some("rime-moran"));
        assert_eq!(doc.recipe.dependencies.len(), 2);
        assert_eq!(doc.steps.len(), 3);

        let params = resolve_params(
            &doc.params,
            &[("variant".to_string(), "hans".to_string())],
            true,
        )
        .unwrap();
        assert_eq!(
            expand_plum2_template("moran-{variant}:standard", &params).unwrap(),
            "moran-hans:standard"
        );
        // Must not touch inline YAML mappings.
        assert_eq!(
            expand_plum2_template("{ __include: foo }", &params).unwrap(),
            "{ __include: foo }"
        );
        assert!(expand_plum2_template("{missing}", &params).is_err());
        assert!(
            resolve_params(
                &doc.params,
                &[("variant".to_string(), "bad".to_string())],
                true
            )
            .is_err()
        );
        assert!(
            resolve_params(
                &doc.params,
                &[("unknown".to_string(), "x".to_string())],
                true
            )
            .is_err()
        );
    }

    #[test]
    fn glob_matches_recursive_and_root_patterns() {
        assert!(plum_glob_matches("*.yaml", "moran.schema.yaml"));
        assert!(!plum_glob_matches("*.yaml", "sub/moran.schema.yaml"));
        assert!(plum_glob_matches("**/*.yaml", "moran.schema.yaml"));
        assert!(plum_glob_matches("**/*.yaml", "sub/a/moran.schema.yaml"));
        assert!(plum_glob_matches("lua/**", "lua/moran.lua"));
        assert!(plum_glob_matches("lua/**", "lua/sub/helper.lua"));
        assert!(plum_glob_matches("opencc/*", "opencc/emoji.json"));
        assert!(!plum_glob_matches("opencc/*", "opencc/sub/emoji.json"));
        assert!(plum_glob_matches("**", "anything/here.txt"));
        assert!(plum_glob_matches(
            "moran*.dict.yaml",
            "moran.base.dict.yaml"
        ));
        assert!(plum_glob_matches("a?c.yaml", "abc.yaml"));
    }

    #[test]
    fn resolves_default_vs_explicit_install_rules() {
        let tmp = std::env::temp_dir().join("rime_desktop_plum2_install_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("lua/sub")).unwrap();
        fs::create_dir_all(tmp.join("opencc")).unwrap();
        fs::write(tmp.join("demo.schema.yaml"), "schema:\n  schema_id: demo\n").unwrap();
        fs::write(tmp.join("demo.custom.yaml"), "patch: {}\n").unwrap();
        fs::write(tmp.join("custom_phrase.txt"), "hi").unwrap();
        fs::write(tmp.join("README.md"), "doc").unwrap();
        fs::write(tmp.join("LICENSE.txt"), "mit").unwrap();
        fs::write(tmp.join("recipe.toml"), "[recipe]\nid='demo'\n").unwrap();
        fs::write(tmp.join("lua/sub/a.lua"), "-- lua").unwrap();
        fs::write(tmp.join("opencc/a.json"), "{}").unwrap();
        fs::write(tmp.join("model.gram"), "gram").unwrap();

        let defaults = resolve_plum2_install_files(&tmp, None).unwrap();
        let def_paths: Vec<&str> = defaults.iter().map(|(_, d)| d.as_str()).collect();
        assert_eq!(
            def_paths,
            vec![
                "custom_phrase.txt",
                "demo.schema.yaml",
                "lua/sub/a.lua",
                "model.gram",
                "opencc/a.json",
            ]
        );

        let rules = InstallRules {
            source: vec!["*.yaml".into()],
            assets: vec!["lua/**".into()],
            exclude: vec!["*.custom.yaml".into()],
        };
        let explicit = resolve_plum2_install_files(&tmp, Some(&rules)).unwrap();
        let exp_paths: Vec<&str> = explicit.iter().map(|(_, d)| d.as_str()).collect();
        assert_eq!(exp_paths, vec!["demo.schema.yaml", "lua/sub/a.lua"]);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn converts_patch_step_and_provides_entries() {
        let inc = step_patch_to_spec(&PatchStepSpec {
            config: "moran".into(),
            key: "__include".into(),
            value: "grammar:/hans".into(),
        })
        .unwrap();
        assert_eq!(inc.target_file, "moran.custom.yaml");
        assert_eq!(
            inc.ops[0],
            RecipePatchOp::IncludePatch {
                target: "grammar:/hans".into()
            }
        );

        assert_eq!(
            provides_entry_to_rel_path("schema:luna_pinyin").as_deref(),
            Some("luna_pinyin.schema.yaml")
        );
        assert_eq!(
            provides_entry_to_rel_path("essay").as_deref(),
            Some("essay.txt")
        );
        assert_eq!(
            provides_entry_to_rel_path("gram:zh-hans-t-essay-bgw").as_deref(),
            Some("zh-hans-t-essay-bgw.gram")
        );
    }
}
