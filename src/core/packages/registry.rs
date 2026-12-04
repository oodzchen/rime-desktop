use crate::core::packages::manifest::normalize_rel_path;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageSource {
    GitHubRecipe {
        repo: String,
        branch: Option<String>,
        recipe_path: Option<String>,
        args: Vec<(String, String)>,
    },
    GitHubReleaseAsset {
        repo: String,
        release_tag: Option<String>,
        asset_pattern: String,
        install_path: String,
    },
}

impl PackageSource {
    pub fn repo(&self) -> &str {
        match self {
            PackageSource::GitHubRecipe { repo, .. } => repo,
            PackageSource::GitHubReleaseAsset { repo, .. } => repo,
        }
    }

    /// Returns the canonical upstream GitHub repository URL (without any mirror prefix).
    pub fn repo_url(&self) -> String {
        format!("https://github.com/{}", self.repo())
    }

    pub fn recipe_label(&self) -> String {
        match self {
            PackageSource::GitHubRecipe { recipe_path, .. } => {
                recipe_path.clone().unwrap_or_else(|| "all".to_string())
            }
            PackageSource::GitHubReleaseAsset { asset_pattern, .. } => asset_pattern.clone(),
        }
    }

    pub fn to_source_spec(&self) -> String {
        match self {
            PackageSource::GitHubRecipe {
                repo,
                branch,
                recipe_path,
                args,
            } => {
                let mut out = repo.clone();
                if let Some(b) = branch {
                    out.push('@');
                    out.push_str(b);
                }
                if let Some(rp) = recipe_path {
                    out.push(':');
                    out.push_str(rp);
                } else if !args.is_empty() {
                    out.push(':');
                }
                if !args.is_empty() {
                    out.push(':');
                    let pairs: Vec<String> = args.iter().map(|(k, v)| format!("{k}={v}")).collect();
                    out.push_str(&pairs.join(","));
                }
                out
            }
            PackageSource::GitHubReleaseAsset {
                repo,
                release_tag,
                asset_pattern,
                install_path,
            } => {
                let tag = release_tag.as_deref().unwrap_or("latest");
                format!("release:{repo}:{tag}:{asset_pattern}:{install_path}")
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    pub source: PackageSource,
    /// Marker file groups under `user_dir`: any non-empty group whose files all exist marks the package locally installed.
    pub detect_markers: &'static [&'static [&'static str]],
    /// Built-in dependency package IDs that should be satisfied before installing this package.
    pub dependencies: &'static [&'static str],
    /// Large base distributions that overwrite `default.yaml` / shared scripts; hide one-click uninstall.
    pub is_base_distribution: bool,
}

pub fn builtin_catalog() -> Vec<CatalogEntry> {
    vec![
        CatalogEntry {
            id: "iDvel/rime-ice".to_string(),
            name: "雾凇拼音".to_string(),
            category: "综合方案".to_string(),
            description: "长期维护的简体中文拼音配置，含全拼/双拼、海量词库与 Lua 扩展".to_string(),
            source: PackageSource::GitHubRecipe {
                repo: "iDvel/rime-ice".to_string(),
                branch: Some("main".to_string()),
                recipe_path: None,
                args: Vec::new(),
            },
            detect_markers: &[&["rime_ice.schema.yaml"]],
            dependencies: &[],
            is_base_distribution: true,
        },
        CatalogEntry {
            id: "iDvel/rime-ice:others/recipes/cn_dicts".to_string(),
            name: "雾凇中文词库".to_string(),
            category: "词库更新".to_string(),
            description: "仅更新雾凇拼音中文词库（cn_dicts），保留个人配置与方案".to_string(),
            source: PackageSource::GitHubRecipe {
                repo: "iDvel/rime-ice".to_string(),
                branch: Some("main".to_string()),
                recipe_path: Some("others/recipes/cn_dicts".to_string()),
                args: Vec::new(),
            },
            detect_markers: &[&["cn_dicts/8105.dict.yaml"], &["cn_dicts/base.dict.yaml"]],
            dependencies: &[],
            is_base_distribution: false,
        },
        CatalogEntry {
            id: "Mintimate/oh-my-rime".to_string(),
            name: "薄荷输入法 (oh-my-rime)".to_string(),
            category: "综合方案".to_string(),
            description: "现代化 Rime 拼音整合方案，支持全拼、小鹤双拼、九键与丰富脚本".to_string(),
            source: PackageSource::GitHubRecipe {
                repo: "Mintimate/oh-my-rime".to_string(),
                branch: Some("main".to_string()),
                recipe_path: None,
                args: Vec::new(),
            },
            detect_markers: &[&["rime_mint.schema.yaml"], &["rime_mint_flypy.schema.yaml"]],
            dependencies: &[],
            is_base_distribution: true,
        },
        CatalogEntry {
            id: "amzxyz/rime_wanxiang".to_string(),
            name: "万象拼音".to_string(),
            category: "综合方案".to_string(),
            description: "支持自然码、小鹤等多种双拼与声调辅码的高精度拼音方案".to_string(),
            source: PackageSource::GitHubRecipe {
                repo: "amzxyz/rime_wanxiang".to_string(),
                branch: None,
                recipe_path: None,
                args: Vec::new(),
            },
            detect_markers: &[&["wanxiang.schema.yaml"], &["wanxiang_pro.schema.yaml"]],
            dependencies: &[],
            is_base_distribution: true,
        },
        CatalogEntry {
            id: "rime-ice-grammar".to_string(),
            name: "万象语法模型".to_string(),
            category: "语法模型".to_string(),
            description: "万象中文八股文语言模型（wanxiang-lts-zh-hans.gram），提升长句整句准确率"
                .to_string(),
            source: PackageSource::GitHubReleaseAsset {
                repo: "amzxyz/RIME-LMDG".to_string(),
                release_tag: Some("LTS".to_string()),
                asset_pattern: "wanxiang-lts-zh-hans.gram".to_string(),
                install_path: "wanxiang-lts-zh-hans.gram".to_string(),
            },
            detect_markers: &[&["wanxiang-lts-zh-hans.gram"]],
            dependencies: &[],
            is_base_distribution: false,
        },
        CatalogEntry {
            id: "rime/rime-luna-pinyin".to_string(),
            name: "朙月拼音（官方）".to_string(),
            category: "官方方案".to_string(),
            description: "Rime 官方基础朙月拼音输入方案".to_string(),
            source: PackageSource::GitHubRecipe {
                repo: "rime/rime-luna-pinyin".to_string(),
                branch: None,
                recipe_path: None,
                args: Vec::new(),
            },
            detect_markers: &[
                &["luna_pinyin.schema.yaml", "luna_pinyin.dict.yaml"],
                &["luna_pinyin_simp.schema.yaml", "luna_pinyin.dict.yaml"],
            ],
            dependencies: &[],
            is_base_distribution: false,
        },
        CatalogEntry {
            id: "rime/rime-double-pinyin".to_string(),
            name: "双拼方案集（官方）".to_string(),
            category: "官方方案".to_string(),
            description: "Rime 官方双拼系列（自然码、小鹤、微软、智能 ABC、搜狗、紫光）"
                .to_string(),
            source: PackageSource::GitHubRecipe {
                repo: "rime/rime-double-pinyin".to_string(),
                branch: None,
                recipe_path: None,
                args: Vec::new(),
            },
            detect_markers: &[
                &["double_pinyin.schema.yaml"],
                &["double_pinyin_flypy.schema.yaml"],
            ],
            dependencies: &["rime/rime-luna-pinyin"],
            is_base_distribution: false,
        },
        CatalogEntry {
            id: "rime/rime-wubi".to_string(),
            name: "五笔86（官方）".to_string(),
            category: "官方方案".to_string(),
            description: "Rime 官方五笔字型 86 版输入方案".to_string(),
            source: PackageSource::GitHubRecipe {
                repo: "rime/rime-wubi".to_string(),
                branch: None,
                recipe_path: None,
                args: Vec::new(),
            },
            detect_markers: &[&["wubi86.schema.yaml"], &["wubi_pinyin.schema.yaml"]],
            dependencies: &["rime/rime-luna-pinyin"],
            is_base_distribution: false,
        },
        CatalogEntry {
            id: "rime/rime-cangjie".to_string(),
            name: "仓颉五代（官方）".to_string(),
            category: "官方方案".to_string(),
            description: "Rime 官方仓颉五代输入方案".to_string(),
            source: PackageSource::GitHubRecipe {
                repo: "rime/rime-cangjie".to_string(),
                branch: None,
                recipe_path: None,
                args: Vec::new(),
            },
            detect_markers: &[&["cangjie5.schema.yaml"]],
            dependencies: &["rime/rime-luna-pinyin"],
            is_base_distribution: false,
        },
        CatalogEntry {
            id: "rime/rime-emoji".to_string(),
            name: "Emoji 滤镜（官方）".to_string(),
            category: "官方扩展".to_string(),
            description: "Rime 官方 Emoji 表情符号 OpenCC 候选扩展".to_string(),
            source: PackageSource::GitHubRecipe {
                repo: "rime/rime-emoji".to_string(),
                branch: None,
                recipe_path: None,
                args: Vec::new(),
            },
            detect_markers: &[&["emoji_suggestion.yaml"], &["opencc/emoji_category.txt"]],
            dependencies: &[],
            is_base_distribution: false,
        },
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedPackageScope {
    UserDir,
    SharedDir,
}

pub fn is_locally_installed(user_dir: &Path, entry: &CatalogEntry) -> bool {
    entry
        .detect_markers
        .iter()
        .any(|group| !group.is_empty() && group.iter().all(|rel| user_dir.join(rel).is_file()))
}

/// Checks if a package's marker files exist across `user_dir` or any `shared_dirs`.
pub fn is_installed_in_dirs(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
    entry: &CatalogEntry,
) -> bool {
    entry.detect_markers.iter().any(|group| {
        !group.is_empty()
            && group.iter().all(|rel| {
                user_dir.join(rel).is_file() || shared_dirs.iter().any(|d| d.join(rel).is_file())
            })
    })
}

/// Detects whether a catalog package exists in `user_dir` (preferred) or in any `shared_dirs`.
pub fn detect_package_scope(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
    entry: &CatalogEntry,
) -> Option<DetectedPackageScope> {
    if is_locally_installed(user_dir, entry) {
        Some(DetectedPackageScope::UserDir)
    } else if is_installed_in_dirs(user_dir, shared_dirs, entry) {
        Some(DetectedPackageScope::SharedDir)
    } else {
        None
    }
}

/// Detects built-in catalog packages present in `user_dir` or `shared_dirs`,
/// recording whether each was found in the user directory or a system shared directory.
pub fn detect_local_packages(
    user_dir: &Path,
    shared_dirs: &[PathBuf],
    catalog: &[CatalogEntry],
) -> HashMap<String, DetectedPackageScope> {
    catalog
        .iter()
        .filter_map(|entry| {
            detect_package_scope(user_dir, shared_dirs, entry)
                .map(|scope| (entry.id.clone(), scope))
        })
        .collect()
}

fn validate_repo_slug(repo: &str) -> Result<String, String> {
    let trimmed = repo.trim().trim_end_matches('/');
    let mut parts = trimmed.split('/');
    let owner = parts.next().unwrap_or("");
    let name = parts.next().unwrap_or("");
    if owner.is_empty()
        || name.is_empty()
        || parts.next().is_some()
        || !is_valid_slug_part(owner)
        || !is_valid_slug_part(name)
    {
        return Err(format!("无效的仓库名称 `{repo}`，应为 owner/repo 格式"));
    }
    Ok(format!("{owner}/{name}"))
}

fn is_valid_slug_part(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn parse_args_segment(raw: &str) -> Result<Vec<(String, String)>, String> {
    let mut args = Vec::new();
    for pair in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let Some((k, v)) = pair.split_once('=') else {
            return Err(format!("无效的配方参数 `{pair}`，应为 key=value 格式"));
        };
        let k = k.trim();
        let v = v.trim();
        if k.is_empty() {
            return Err(format!("无效的配方参数 `{pair}`"));
        }
        args.push((k.to_string(), v.to_string()));
    }
    Ok(args)
}

/// Parses a `plum`-compatible recipe specification into a `CatalogEntry`:
/// - `https://github.com/owner/repo`
/// - `owner/repo`
/// - `owner/repo@branch`
/// - `owner/repo:path/to/recipe`
/// - `owner/repo@branch:path/to/recipe:k=v,k2=v2`
/// - Official plum shorthand like `luna-pinyin`, `double-pinyin`, `wubi`, `rime-emoji`
pub fn parse_custom_spec(raw: &str) -> Result<CatalogEntry, String> {
    let mut input = raw.trim();
    if input.is_empty() {
        return Err(
            "请输入配方标识符（例如 owner/repo 或 iDvel/rime-ice:others/recipes/cn_dicts）"
                .to_string(),
        );
    }

    if let Some(rest) = input
        .strip_prefix("https://github.com/")
        .or_else(|| input.strip_prefix("http://github.com/"))
    {
        input = rest.trim_end_matches('/');
        if let Some(stripped) = input.strip_suffix(".git") {
            input = stripped;
        }
    }

    let mut segs = input.splitn(3, ':');
    let head = segs.next().unwrap_or("").trim();
    let recipe_seg = segs.next().map(str::trim);
    let args_seg = segs.next().map(str::trim);

    let (repo_part, branch) = match head.split_once('@') {
        Some((r, b)) => {
            let b = b.trim();
            if b.is_empty() {
                return Err("`@` 后的分支或标签名称不能为空".to_string());
            }
            (r.trim(), Some(b.to_string()))
        }
        None => (head, None),
    };

    let repo = if repo_part.contains('/') {
        validate_repo_slug(repo_part)?
    } else {
        if !is_valid_slug_part(repo_part) {
            return Err(format!("无效的官方配方名称 `{repo_part}`"));
        }
        let mapped = if repo_part.starts_with("rime-") {
            format!("rime/{repo_part}")
        } else {
            format!("rime/rime-{repo_part}")
        };
        validate_repo_slug(&mapped)?
    };

    let recipe_path = match recipe_seg {
        Some("") | None => None,
        Some(p) => Some(normalize_rel_path(p)?),
    };

    let args = match args_seg {
        Some(a) if !a.is_empty() => parse_args_segment(a)?,
        _ => Vec::new(),
    };

    let source = PackageSource::GitHubRecipe {
        repo: repo.clone(),
        branch,
        recipe_path: recipe_path.clone(),
        args,
    };

    let id = match &recipe_path {
        Some(rp) => format!("{repo}:{rp}"),
        None => repo.clone(),
    };
    let name = match &recipe_path {
        Some(rp) => {
            let short = rp
                .rsplit('/')
                .next()
                .unwrap_or(rp)
                .trim_end_matches(".recipe.yaml")
                .trim_end_matches(".yaml");
            format!("{repo} ({short})")
        }
        None => repo.clone(),
    };

    Ok(CatalogEntry {
        id,
        name,
        category: "自定义配方".to_string(),
        description: format!("通过 plum 配方标识 `{}` 安装", raw.trim()),
        source,
        detect_markers: &[],
        dependencies: &[],
        is_base_distribution: false,
    })
}

/// Restores a `PackageSource` from `.rime-desktop-packages.yaml`'s `source_spec`.
pub fn source_from_spec(spec: &str) -> Result<PackageSource, String> {
    if let Some(rest) = spec.strip_prefix("release:") {
        let parts: Vec<&str> = rest.splitn(4, ':').collect();
        if parts.len() != 4 {
            return Err(format!("无效的 Release 源标识：{spec}"));
        }
        let repo = validate_repo_slug(parts[0])?;
        let release_tag = match parts[1].trim() {
            "" | "latest" => None,
            tag => Some(tag.to_string()),
        };
        let asset_pattern = parts[2].trim().to_string();
        if asset_pattern.is_empty() {
            return Err(format!("Release 资产模式不能为空：{spec}"));
        }
        let install_path = if parts[3].trim().is_empty() {
            String::new()
        } else {
            normalize_rel_path(parts[3])?
        };
        return Ok(PackageSource::GitHubReleaseAsset {
            repo,
            release_tag,
            asset_pattern,
            install_path,
        });
    }
    Ok(parse_custom_spec(spec)?.source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_various_plum_specs() {
        let simple = parse_custom_spec("iDvel/rime-ice").unwrap();
        assert_eq!(simple.id, "iDvel/rime-ice");
        assert_eq!(
            simple.source,
            PackageSource::GitHubRecipe {
                repo: "iDvel/rime-ice".into(),
                branch: None,
                recipe_path: None,
                args: vec![],
            }
        );

        let url = parse_custom_spec("https://github.com/Mintimate/oh-my-rime.git/").unwrap();
        assert_eq!(url.id, "Mintimate/oh-my-rime");

        let sub = parse_custom_spec(
            "iDvel/rime-ice@main:others/recipes/config:schema=double_pinyin_flypy",
        )
        .unwrap();
        assert_eq!(sub.id, "iDvel/rime-ice:others/recipes/config");
        assert_eq!(
            sub.source,
            PackageSource::GitHubRecipe {
                repo: "iDvel/rime-ice".into(),
                branch: Some("main".into()),
                recipe_path: Some("others/recipes/config".into()),
                args: vec![("schema".into(), "double_pinyin_flypy".into())],
            }
        );

        let official = parse_custom_spec("luna-pinyin").unwrap();
        assert_eq!(official.id, "rime/rime-luna-pinyin");
    }

    #[test]
    fn rejects_invalid_specs() {
        assert!(parse_custom_spec("").is_err());
        assert!(parse_custom_spec("a/b/c").is_err());
        assert!(parse_custom_spec("owner/repo:../evil").is_err());
    }

    #[test]
    fn roundtrips_release_source_spec() {
        let src = PackageSource::GitHubReleaseAsset {
            repo: "amzxyz/RIME-LMDG".into(),
            release_tag: Some("LTS".into()),
            asset_pattern: "wanxiang-lts-zh-hans.gram".into(),
            install_path: "wanxiang-lts-zh-hans.gram".into(),
        };
        let spec = src.to_source_spec();
        assert_eq!(source_from_spec(&spec).unwrap(), src);
    }

    #[test]
    fn repo_url_returns_canonical_github_url_for_catalog_and_custom_sources() {
        for entry in builtin_catalog() {
            let url = entry.source.repo_url();
            assert!(url.starts_with("https://github.com/"));
            assert_eq!(url, format!("https://github.com/{}", entry.source.repo()));
        }

        let recipe = parse_custom_spec("iDvel/rime-ice@main:others/recipes/cn_dicts").unwrap();
        assert_eq!(
            recipe.source.repo_url(),
            "https://github.com/iDvel/rime-ice"
        );

        let release = PackageSource::GitHubReleaseAsset {
            repo: "amzxyz/RIME-LMDG".into(),
            release_tag: Some("LTS".into()),
            asset_pattern: "wanxiang-lts-zh-hans.gram".into(),
            install_path: "wanxiang-lts-zh-hans.gram".into(),
        };
        assert_eq!(release.repo_url(), "https://github.com/amzxyz/RIME-LMDG");
    }

    #[test]
    fn detects_locally_installed_catalog_packages() {
        let tmp = std::env::temp_dir().join("rime_desktop_local_detect_test");
        let _ = std::fs::remove_dir_all(&tmp);
        let user_dir = tmp.join("user");
        let shared_dir = tmp.join("shared");
        std::fs::create_dir_all(user_dir.join("cn_dicts")).unwrap();
        std::fs::create_dir_all(shared_dir.join("cn_dicts")).unwrap();

        // Preinstalled system files in shared_dir (e.g., /usr/share/rime-data).
        std::fs::write(
            shared_dir.join("rime_ice.schema.yaml"),
            "schema:\n  schema_id: rime_ice\n",
        )
        .unwrap();
        std::fs::write(shared_dir.join("cn_dicts/base.dict.yaml"), "test").unwrap();

        // User files in user_dir (including an override in cn_dicts to verify UserDir priority).
        std::fs::write(user_dir.join("cn_dicts/8105.dict.yaml"), "user").unwrap();
        std::fs::write(
            user_dir.join("wanxiang.schema.yaml"),
            "schema:\n  schema_id: wanxiang\n",
        )
        .unwrap();
        std::fs::write(user_dir.join("wanxiang-lts-zh-hans.gram"), "gram").unwrap();
        std::fs::write(
            user_dir.join("luna_pinyin.schema.yaml"),
            "schema:\n  schema_id: luna_pinyin\n",
        )
        .unwrap();
        std::fs::write(
            user_dir.join("luna_pinyin.dict.yaml"),
            "name: luna_pinyin\n",
        )
        .unwrap();

        let catalog = builtin_catalog();
        let detected = detect_local_packages(&user_dir, &[shared_dir], &catalog);
        assert_eq!(
            detected.get("iDvel/rime-ice"),
            Some(&DetectedPackageScope::SharedDir)
        );
        assert_eq!(
            detected.get("iDvel/rime-ice:others/recipes/cn_dicts"),
            Some(&DetectedPackageScope::UserDir)
        );
        assert_eq!(
            detected.get("amzxyz/rime_wanxiang"),
            Some(&DetectedPackageScope::UserDir)
        );
        assert_eq!(
            detected.get("rime-ice-grammar"),
            Some(&DetectedPackageScope::UserDir)
        );
        assert_eq!(
            detected.get("rime/rime-luna-pinyin"),
            Some(&DetectedPackageScope::UserDir)
        );
        assert!(!detected.contains_key("Mintimate/oh-my-rime"));
        assert!(!detected.contains_key("rime/rime-wubi"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
