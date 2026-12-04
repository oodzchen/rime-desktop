use crate::core::types::SavedAppConfig;
use crate::core::yaml_io::write_atomic;
use std::fs;
use std::path::PathBuf;

fn app_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("rime-desktop").join("settings.yaml"))
}

pub fn load_saved_app_config() -> Option<SavedAppConfig> {
    let path = app_config_path()?;
    let raw = fs::read_to_string(path).ok()?;
    serde_yaml_ng::from_str::<SavedAppConfig>(&raw).ok()
}

pub fn save_app_config(cfg: &SavedAppConfig) -> Result<(), String> {
    let path = app_config_path().ok_or_else(|| "无法定位应用配置目录".to_string())?;
    let body = serde_yaml_ng::to_string(cfg).map_err(|e| format!("序列化应用配置失败：{e}"))?;
    write_atomic(&path, &body)
}
