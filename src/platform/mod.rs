mod app_settings;
mod fcitx5;

pub use crate::core::types::{FrontendKind, NetworkSettings, RimeProfile, SavedAppConfig};
pub use crate::platform::app_settings::{load_saved_app_config, save_app_config};
#[allow(unused_imports)]
pub use crate::platform::fcitx5::{
    DeploySnapshot, apply_schema_after_deploy, capture_deploy_snapshot, next_deploy_generation,
    run_post_deploy_sync,
};

use crate::platform::fcitx5::{fcitx5_get_current_schema, trigger_fcitx5_subconfig};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Detects the preferred Simplified Chinese UI font family for the current OS.
pub fn detect_cjk_font_family() -> String {
    #[cfg(target_os = "linux")]
    {
        if let Ok(out) = Command::new("fc-match")
            .args(["-f", "%{family}\n", ":lang=zh-cn"])
            .output()
            && out.status.success()
        {
            let raw = String::from_utf8_lossy(&out.stdout);
            if let Some(first_line) = raw.lines().next()
                && let Some(family) = first_line.split(',').next()
            {
                let trimmed = family.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
        "Noto Sans CJK SC".to_string()
    }
    #[cfg(target_os = "macos")]
    {
        "PingFang SC".to_string()
    }
    #[cfg(target_os = "windows")]
    {
        "Microsoft YaHei UI".to_string()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        "Noto Sans CJK SC".to_string()
    }
}

pub fn default_shared_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "linux")]
    {
        for candidate in [
            "/usr/share/rime-data",
            "/usr/local/share/rime-data",
            "/var/lib/rime-data",
        ] {
            let path = PathBuf::from(candidate);
            if path.is_dir() {
                dirs.push(path);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for app in squirrel_app_candidates() {
            let path = app.join("Contents").join("SharedSupport");
            if path.is_dir() {
                dirs.push(path);
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        for env_key in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Ok(base) = std::env::var(env_key) {
                let rime_root = PathBuf::from(base).join("Rime");
                if let Ok(entries) = std::fs::read_dir(rime_root) {
                    let mut dirs_found: Vec<PathBuf> = entries
                        .flatten()
                        .map(|e| e.path().join("data"))
                        .filter(|p| p.is_dir())
                        .collect();
                    dirs_found.sort();
                    dirs_found.reverse();
                    dirs.extend(dirs_found);
                }
            }
        }
    }
    dirs
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RimeDownloadLink {
    pub name: &'static str,
    pub description: &'static str,
    pub url: &'static str,
}

pub fn platform_display_name() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        "Linux"
    }
    #[cfg(target_os = "macos")]
    {
        "macOS"
    }
    #[cfg(target_os = "windows")]
    {
        "Windows"
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        "当前系统"
    }
}

pub fn platform_rime_download_links() -> Vec<RimeDownloadLink> {
    #[cfg(target_os = "linux")]
    {
        vec![
            RimeDownloadLink {
                name: "Fcitx5-Rime（推荐）",
                description: "通过发行版包管理器安装 fcitx5-rime，启用一次 Rime 输入法即可生成配置目录",
                url: "https://fcitx-im.org/wiki/Rime",
            },
            RimeDownloadLink {
                name: "IBus-Rime",
                description: "适用于 GNOME / IBus 环境的 Rime 输入法前端",
                url: "https://github.com/rime/ibus-rime",
            },
            RimeDownloadLink {
                name: "Rime 官方下载页",
                description: "查看各 Linux 发行版的 Rime 安装说明",
                url: "https://rime.im/download/",
            },
        ]
    }
    #[cfg(target_os = "macos")]
    {
        vec![
            RimeDownloadLink {
                name: "鼠须管 (Squirrel) · Rime 官网下载",
                description: "macOS 官方 Rime 输入法安装包",
                url: "https://rime.im/download/",
            },
            RimeDownloadLink {
                name: "鼠须管 (Squirrel) · GitHub Releases",
                description: "获取最新版本安装包与发布说明",
                url: "https://github.com/rime/squirrel/releases",
            },
        ]
    }
    #[cfg(target_os = "windows")]
    {
        vec![
            RimeDownloadLink {
                name: "小狼毫 (Weasel) · Rime 官网下载",
                description: "Windows 官方 Rime 输入法安装包",
                url: "https://rime.im/download/",
            },
            RimeDownloadLink {
                name: "小狼毫 (Weasel) · GitHub Releases",
                description: "获取最新版本安装包与发布说明",
                url: "https://github.com/rime/weasel/releases",
            },
        ]
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        vec![RimeDownloadLink {
            name: "Rime 官方下载页",
            description: "前往中州韵官网了解各平台安装方式",
            url: "https://rime.im/download/",
        }]
    }
}

/// Filters candidate Rime profiles, keeping only directories that actually exist on disk.
fn filter_existing_profiles(candidates: Vec<RimeProfile>) -> Vec<RimeProfile> {
    candidates.into_iter().filter(|p| p.exists).collect()
}

/// Detects existing Rime profiles for the current operating system.
pub fn detect_profiles() -> Vec<RimeProfile> {
    let shared_dirs = default_shared_dirs();
    let mut profiles = Vec::new();

    #[cfg(target_os = "linux")]
    {
        if let Some(data_dir) = dirs::data_dir() {
            let fcitx5_dir = data_dir.join("fcitx5").join("rime");
            let exists = fcitx5_dir.is_dir();
            profiles.push(RimeProfile {
                frontend: FrontendKind::Fcitx5,
                label: "Fcitx5".to_string(),
                user_dir: fcitx5_dir,
                shared_dirs: shared_dirs.clone(),
                exists,
            });
        }
        if let Some(config_dir) = dirs::config_dir() {
            let ibus_dir = config_dir.join("ibus").join("rime");
            let exists = ibus_dir.is_dir();
            profiles.push(RimeProfile {
                frontend: FrontendKind::IBus,
                label: "IBus".to_string(),
                user_dir: ibus_dir,
                shared_dirs: shared_dirs.clone(),
                exists,
            });
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            let squirrel_dir = home.join("Library").join("Rime");
            let exists = squirrel_dir.is_dir();
            profiles.push(RimeProfile {
                frontend: FrontendKind::Squirrel,
                label: "鼠须管".to_string(),
                user_dir: squirrel_dir,
                shared_dirs: shared_dirs.clone(),
                exists,
            });
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(roaming) = dirs::config_dir() {
            let weasel_dir = roaming.join("Rime");
            let exists = weasel_dir.is_dir();
            profiles.push(RimeProfile {
                frontend: FrontendKind::Weasel,
                label: "小狼毫".to_string(),
                user_dir: weasel_dir,
                shared_dirs: shared_dirs.clone(),
                exists,
            });
        }
    }

    filter_existing_profiles(profiles)
}

/// Expands leading `~` in user-typed paths.
pub fn expand_user_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    } else if trimmed == "~"
        && let Some(home) = dirs::home_dir()
    {
        return home;
    }
    PathBuf::from(trimmed)
}

/// Resolves a profile from a typed directory path, matching detected frontends if applicable.
pub fn resolve_profile_for_dir(path: PathBuf, detected: &[RimeProfile]) -> RimeProfile {
    if let Some(matched) = detected.iter().find(|p| p.user_dir == path) {
        return matched.clone();
    }
    let exists = path.is_dir();
    let lower = path.to_string_lossy().to_lowercase();
    let frontend = if lower.contains("fcitx5") {
        FrontendKind::Fcitx5
    } else if lower.contains("ibus") {
        FrontendKind::IBus
    } else if lower.contains("library/rime") {
        FrontendKind::Squirrel
    } else if cfg!(target_os = "windows")
        || lower.contains("weasel")
        || path.join("weasel.yaml").is_file()
        || path.join("weasel.custom.yaml").is_file()
    {
        FrontendKind::Weasel
    } else {
        FrontendKind::Custom
    };
    RimeProfile {
        frontend,
        label: frontend.display_name().to_string(),
        user_dir: path,
        shared_dirs: default_shared_dirs(),
        exists,
    }
}

/// Triggers Rime deployment for the selected profile.
pub fn deploy_profile(profile: &RimeProfile) -> Result<String, String> {
    match profile.frontend {
        FrontendKind::Fcitx5 => trigger_fcitx5_subconfig("deploy", "重新部署"),
        FrontendKind::IBus => trigger_ibus_deploy(&profile.user_dir, &profile.shared_dirs),
        FrontendKind::Squirrel => trigger_squirrel("--reload", "鼠须管重新部署"),
        FrontendKind::Weasel => trigger_weasel("/deploy", "小狼毫重新部署"),
        FrontendKind::Custom => {
            Err("当前为自定义目录，请在对应输入法前端手动执行重新部署。".to_string())
        }
    }
}

/// Queries the live active schema from the running frontend (Fcitx5 D-Bus) if available.
pub fn query_active_schema_runtime(profile: &RimeProfile) -> Option<String> {
    if profile.frontend != FrontendKind::Fcitx5 {
        return None;
    }
    fcitx5_get_current_schema()
}

/// Triggers Rime user data sync for the selected profile.
#[allow(dead_code)]
pub fn sync_profile(profile: &RimeProfile) -> Result<String, String> {
    match profile.frontend {
        FrontendKind::Fcitx5 => trigger_fcitx5_subconfig("sync", "用户资料同步"),
        FrontendKind::Squirrel => trigger_squirrel("--sync", "鼠须管同步"),
        FrontendKind::Weasel => trigger_weasel("/sync", "小狼毫同步"),
        FrontendKind::IBus | FrontendKind::Custom => {
            Err("当前前端暂不支持直接触发同步操作。".to_string())
        }
    }
}

fn trigger_ibus_deploy(user_dir: &Path, shared_dirs: &[PathBuf]) -> Result<String, String> {
    let shared = shared_dirs
        .first()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "/usr/share/rime-data".to_string());
    let user = user_dir.to_string_lossy().to_string();
    trigger_command(
        "rime_deployer",
        &["--build", &user, &shared],
        "IBus 重新部署",
    )
}

fn trigger_weasel(flag: &str, label: &str) -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        for env_key in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Ok(base) = std::env::var(env_key) {
                let rime_root = PathBuf::from(base).join("Rime");
                if let Ok(entries) = std::fs::read_dir(rime_root) {
                    let mut exes: Vec<PathBuf> = entries
                        .flatten()
                        .map(|e| e.path().join("WeaselDeployer.exe"))
                        .filter(|p| p.is_file())
                        .collect();
                    exes.sort();
                    exes.reverse();
                    if let Some(exe) = exes.first() {
                        return trigger_command(&exe.to_string_lossy(), &[flag], label);
                    }
                }
            }
        }
    }
    trigger_command("WeaselDeployer.exe", &[flag], label)
}

#[cfg(target_os = "macos")]
fn squirrel_app_candidates() -> Vec<PathBuf> {
    let mut apps = vec![PathBuf::from("/Library/Input Methods/Squirrel.app")];
    if let Some(home) = dirs::home_dir() {
        apps.push(home.join("Library/Input Methods/Squirrel.app"));
    }
    apps
}

fn trigger_squirrel(flag: &str, label: &str) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        for app in squirrel_app_candidates() {
            let exe = app.join("Contents/MacOS/Squirrel");
            if exe.is_file() {
                return trigger_command(&exe.to_string_lossy(), &[flag], label);
            }
        }
    }
    trigger_command(
        "/Library/Input Methods/Squirrel.app/Contents/MacOS/Squirrel",
        &[flag],
        label,
    )
}

fn trigger_command(program: &str, args: &[&str], label: &str) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    match cmd.output() {
        Ok(out) if out.status.success() => Ok(format!("已触发{label}。")),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            Err(format!("{label}失败：{}", stderr.trim()))
        }
        Err(err) => Err(format!("执行 {program} 失败：{err}")),
    }
}

fn open_with_os_default(target: &std::ffi::OsStr, label: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(target);
        c
    };

    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(target);
        c
    };

    #[cfg(target_os = "windows")]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("cmd");
        c.args(["/C", "start", ""]).arg(target);
        c.creation_flags(0x0800_0000);
        c
    };

    cmd.spawn()
        .map(|_| ())
        .map_err(|err| format!("无法{label} {}: {err}", target.to_string_lossy()))
}

/// Open a configuration file in the OS default editor/viewer without blocking the UI.
pub fn open_file_in_default_editor(path: &Path) -> Result<(), String> {
    open_with_os_default(path.as_os_str(), "用系统默认编辑器打开")
}

/// Open a web URL in the OS default browser without blocking the UI.
pub fn open_url_in_browser(url: &str) -> Result<(), String> {
    open_with_os_default(std::ffi::OsStr::new(url), "在浏览器中打开")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_existing_profiles_drops_missing_directories() {
        let candidates = vec![
            RimeProfile {
                frontend: FrontendKind::Fcitx5,
                label: "Fcitx5".to_string(),
                user_dir: PathBuf::from("/tmp/fcitx5-rime"),
                shared_dirs: vec![],
                exists: true,
            },
            RimeProfile {
                frontend: FrontendKind::IBus,
                label: "IBus".to_string(),
                user_dir: PathBuf::from("/tmp/ibus-rime"),
                shared_dirs: vec![],
                exists: false,
            },
        ];

        let filtered = filter_existing_profiles(candidates);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].frontend, FrontendKind::Fcitx5);
    }

    #[test]
    fn filter_existing_profiles_returns_empty_when_none_exist() {
        let candidates = vec![
            RimeProfile {
                frontend: FrontendKind::Fcitx5,
                label: "Fcitx5".to_string(),
                user_dir: PathBuf::from("/tmp/missing-fcitx5"),
                shared_dirs: vec![],
                exists: false,
            },
            RimeProfile {
                frontend: FrontendKind::IBus,
                label: "IBus".to_string(),
                user_dir: PathBuf::from("/tmp/missing-ibus"),
                shared_dirs: vec![],
                exists: false,
            },
        ];

        let filtered = filter_existing_profiles(candidates);
        assert!(filtered.is_empty());
    }

    #[test]
    fn platform_download_links_are_non_empty_https_urls() {
        let links = platform_rime_download_links();
        assert!(!links.is_empty());
        assert!(!platform_display_name().is_empty());
        for link in links {
            assert!(!link.name.is_empty());
            assert!(link.url.starts_with("https://"));
        }
    }
}
