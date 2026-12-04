use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrontendKind {
    Fcitx5,
    IBus,
    Squirrel,
    Weasel,
    Custom,
}

impl FrontendKind {
    pub fn display_name(self) -> &'static str {
        match self {
            FrontendKind::Fcitx5 => "Fcitx5",
            FrontendKind::IBus => "IBus",
            FrontendKind::Squirrel => "鼠须管",
            FrontendKind::Weasel => "小狼毫",
            FrontendKind::Custom => "自定义目录",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RimeProfile {
    pub frontend: FrontendKind,
    pub label: String,
    pub user_dir: PathBuf,
    pub shared_dirs: Vec<PathBuf>,
    pub exists: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct NetworkSettings {
    #[serde(default)]
    pub mirror_prefix: String,
    #[serde(default)]
    pub proxy_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedAppConfig {
    pub frontend: FrontendKind,
    pub user_dir: PathBuf,
    #[serde(default)]
    pub network: NetworkSettings,
}
