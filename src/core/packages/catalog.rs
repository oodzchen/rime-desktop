use crate::core::packages::plum2::{
    CatalogRecipeDef, ParamSpec, parse_catalog_toml, provides_entry_to_rel_path,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const DEFAULT_CATALOG_TOML: &str = include_str!("default_catalog.toml");

#[derive(Debug, Clone)]
pub struct InspectParamOption {
    pub name: String,
    pub description: String,
    pub required: bool,
    pub value: String,
    pub options: Vec<String>,
}

impl InspectParamOption {
    pub fn from_spec(name: &str, spec: &ParamSpec, preset_value: Option<&str>) -> Self {
        let value = preset_value
            .map(str::to_string)
            .or_else(|| spec.default.clone())
            .or_else(|| spec.values.first().cloned())
            .unwrap_or_default();
        Self {
            name: name.to_string(),
            description: spec.description.clone().unwrap_or_default(),
            required: spec.required,
            value,
            options: spec.values.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct InspectSubRecipe {
    pub id: String,
    pub label: String,
    pub description: String,
    pub dependencies: Vec<String>,
    pub params: Vec<InspectParamOption>,
}

impl InspectSubRecipe {
    pub fn from_catalog_def(def: &CatalogRecipeDef, user_args: &[(String, String)]) -> Self {
        let args_map: HashMap<&str, &str> = user_args
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let label = match &def.name {
            Some(n) if !n.trim().is_empty() => format!("{} ({})", n.trim(), def.id),
            _ => def.id.clone(),
        };
        let description = def.description.clone().unwrap_or_default();
        let dependencies = def
            .dependencies
            .iter()
            .map(|d| d.recipe_ref().to_string())
            .collect();
        let params = def
            .params
            .iter()
            .map(|(k, spec)| {
                InspectParamOption::from_spec(k, spec, args_map.get(k.as_str()).copied())
            })
            .collect();
        Self {
            id: def.id.clone(),
            label,
            description,
            dependencies,
            params,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PlumCatalog {
    recipes: Vec<CatalogRecipeDef>,
    index: HashMap<String, usize>,
}

impl PlumCatalog {
    /// Returns the built-in snapshot of the official `rime/plum` catalog.
    pub fn builtin_official() -> Self {
        match parse_catalog_toml(DEFAULT_CATALOG_TOML) {
            Ok(doc) => {
                let mut cat = Self::default();
                for rec in doc.recipes {
                    cat.insert(rec);
                }
                cat
            }
            Err(_) => Self::default(),
        }
    }

    /// Parses a standalone `catalog.toml` string without resolving `includes`.
    pub fn from_toml_str(raw: &str) -> Result<Self, String> {
        let doc = parse_catalog_toml(raw)?;
        let mut cat = Self::default();
        for rec in doc.recipes {
            cat.insert(rec);
        }
        Ok(cat)
    }

    /// Loads `catalog.toml` from disk, recursively merging relative `includes` with cycle protection.
    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let mut visited = HashSet::new();
        Self::load_from_file_inner(path, &mut visited)
    }

    fn load_from_file_inner(path: &Path, visited: &mut HashSet<PathBuf>) -> Result<Self, String> {
        let canonical = path
            .canonicalize()
            .map_err(|e| format!("无法访问名录文件 {}：{e}", path.display()))?;
        if !visited.insert(canonical.clone()) {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&canonical)
            .map_err(|e| format!("读取名录文件 {} 失败：{e}", path.display()))?;
        let doc = parse_catalog_toml(&raw)?;

        let base_dir = canonical.parent().unwrap_or_else(|| Path::new("."));
        let mut merged = Self::default();
        for inc in &doc.includes {
            let inc_path = base_dir.join(inc);
            if inc_path.is_file() {
                let child = Self::load_from_file_inner(&inc_path, visited)?;
                for rec in child.recipes {
                    merged.insert(rec);
                }
            }
        }
        for rec in doc.recipes {
            merged.insert(rec);
        }
        Ok(merged)
    }

    /// Inserts or overrides a recipe entry, preserving `provides` when overriding
    /// an entry with the same `source` and empty new `provides`.
    pub fn insert(&mut self, mut rec: CatalogRecipeDef) {
        if let Some(&idx) = self.index.get(&rec.id) {
            let existing = &self.recipes[idx];
            if rec.provides.is_empty() && rec.source == existing.source {
                rec.provides = existing.provides.clone();
            }
            self.recipes[idx] = rec;
        } else {
            let idx = self.recipes.len();
            self.index.insert(rec.id.clone(), idx);
            self.recipes.push(rec);
        }
    }

    /// Produces a new catalog by overlaying `child` on top of `self` (lexical scope merge).
    pub fn overlay(&self, child: &PlumCatalog) -> Self {
        let mut merged = self.clone();
        for rec in &child.recipes {
            merged.insert(rec.clone());
        }
        merged
    }

    pub fn get(&self, id: &str) -> Option<&CatalogRecipeDef> {
        let clean = id.trim().trim_start_matches(':');
        let idx = *self.index.get(clean)?;
        self.recipes.get(idx)
    }

    /// Returns user-facing selectable recipes (filtering out pure internal branch aliases).
    pub fn selectable_user_recipes(&self) -> Vec<&CatalogRecipeDef> {
        self.recipes
            .iter()
            .filter(|r| !r.is_pure_source_alias())
            .collect()
    }
}

/// Returns `true` when `provides` is non-empty and every declared artifact already exists
/// in `user_dir` or any `shared_dirs`.
pub fn is_provides_satisfied(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
    provides: &[String],
) -> bool {
    if provides.is_empty() {
        return false;
    }
    let mut checked = 0usize;
    for item in provides {
        let Some(rel) = provides_entry_to_rel_path(item) else {
            return false;
        };
        checked += 1;
        let exists =
            user_dir.join(&rel).is_file() || shared_dirs.iter().any(|dir| dir.join(&rel).is_file());
        if !exists {
            return false;
        }
    }
    checked > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_builtin_official_catalog_and_checks_provides() {
        let official = PlumCatalog::builtin_official();
        assert!(official.get("prelude").is_some());
        assert!(official.get("octagram-hans").is_some());
        assert!(official.get("octagram").is_some());
        assert_eq!(
            official
                .get("luna-pinyin")
                .and_then(|r| r.source.as_deref()),
            Some("rime/rime-luna-pinyin")
        );

        let tmp = std::env::temp_dir().join("rime_desktop_catalog_provides_test");
        let _ = fs::remove_dir_all(&tmp);
        let user_dir = tmp.join("user");
        let shared_dir = tmp.join("shared");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&shared_dir).unwrap();
        fs::write(shared_dir.join("stroke.schema.yaml"), "s").unwrap();
        fs::write(user_dir.join("stroke.dict.yaml"), "d").unwrap();

        let stroke = official.get("stroke").unwrap();
        assert!(is_provides_satisfied(
            &user_dir,
            &[shared_dir],
            &stroke.provides
        ));
        assert!(!is_provides_satisfied(&user_dir, &[], &stroke.provides));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn filters_pure_source_aliases_and_preserves_provides_on_overlay() {
        let base = PlumCatalog::from_toml_str(
            r#"
[recipes.moran-hant]
source = "rimeinn/rime-moran@trad"

[recipes.standard]
name = "标准安装"
dependencies = ["moran-{variant}:standard"]
provides = ["schema:moran"]

[recipes.standard.params]
variant = { default = "hant", values = ["hant", "hans"] }
"#,
        )
        .unwrap();
        let selectable: Vec<&str> = base
            .selectable_user_recipes()
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(selectable, vec!["standard"]);

        let child = PlumCatalog::from_toml_str(
            r#"
[recipes.stroke]
name = "五笔"
source = "rime/rime-stroke"
"#,
        )
        .unwrap();
        let merged = base.overlay(&child);
        assert!(merged.get("stroke").is_some());
        assert!(merged.get("standard").is_some());
    }
}
