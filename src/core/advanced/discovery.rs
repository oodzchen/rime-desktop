use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml_ng::Value;

use crate::core::advanced::{AdvancedFileEntry, AdvancedSaveTarget};
use crate::core::types::{FrontendKind, RimeProfile};
use crate::core::yaml_io::parse_rime_yaml_lenient;

/// Resolves the readable path for `filename` (`user_dir` first, then `shared_dirs`, then `user_dir/build`).
pub(super) fn resolve_readable_file(
    profile: &RimeProfile,
    filename: &str,
) -> Option<(PathBuf, bool)> {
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
    let Some(Value::Mapping(schema_map)) = root.get("schema") else {
        return Vec::new();
    };
    let Some(Value::Sequence(deps)) = schema_map.get("dependencies") else {
        return Vec::new();
    };
    deps.iter()
        .filter_map(|v| v.as_str().map(str::trim).map(str::to_string))
        .filter(|s| !s.is_empty())
        .collect()
}

pub(super) fn scan_opencc_json_files(profile: &RimeProfile) -> Vec<String> {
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
            if path.extension().and_then(|e| e.to_str()) == Some("json")
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
                && seen.insert(name.to_string())
            {
                out.push(name.to_string());
            }
        }
    }
    out.sort();
    out
}
