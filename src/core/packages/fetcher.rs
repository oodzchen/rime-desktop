use crate::core::packages::manifest::normalize_rel_path;
use crate::core::packages::registry::PackageSource;
use crate::core::types::NetworkSettings;
use serde_json::Value as JsonValue;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use ureq::{Agent, Proxy};

#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressPhase {
    Resolving,
    Downloading,
    Extracting,
    Installing,
}

#[derive(Debug, Clone)]
pub struct ProgressUpdate {
    pub phase: ProgressPhase,
    pub message: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageError {
    Cancelled,
    Message(String),
}

impl std::fmt::Display for PackageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackageError::Cancelled => write!(f, "操作已取消"),
            PackageError::Message(msg) => write!(f, "{msg}"),
        }
    }
}

impl From<String> for PackageError {
    fn from(value: String) -> Self {
        PackageError::Message(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteVersionInfo {
    pub version: String,
    pub download_url: String,
    pub is_zip: bool,
}

pub struct ArchiveFetcher {
    api_agent: Agent,
    download_agent: Agent,
    mirror_prefix: String,
}

impl ArchiveFetcher {
    pub fn new(network: NetworkSettings) -> Result<Self, String> {
        let proxy = if network.proxy_url.trim().is_empty() {
            Proxy::try_from_env()
        } else {
            Some(
                Proxy::new(network.proxy_url.trim())
                    .map_err(|e| format!("无效的代理地址 `{}`：{e}", network.proxy_url))?,
            )
        };

        let api_agent = Agent::config_builder()
            .proxy(proxy.clone())
            .user_agent(concat!("rime-desktop/", env!("CARGO_PKG_VERSION")))
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .new_agent();

        let download_agent = Agent::config_builder()
            .proxy(proxy)
            .user_agent(concat!("rime-desktop/", env!("CARGO_PKG_VERSION")))
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .build()
            .new_agent();

        Ok(Self {
            api_agent,
            download_agent,
            mirror_prefix: network.mirror_prefix.trim().to_string(),
        })
    }

    /// Rewrites `https://github.com/...` and `https://raw.githubusercontent.com/...` URLs
    /// with the configured mirror prefix, leaving API and local URLs untouched.
    pub fn apply_mirror(url: &str, mirror_prefix: &str) -> String {
        let prefix = mirror_prefix.trim();
        if prefix.is_empty() {
            return url.to_string();
        }
        if !url.starts_with("https://github.com/")
            && !url.starts_with("https://raw.githubusercontent.com/")
        {
            return url.to_string();
        }
        let normalized = if prefix.ends_with('/') {
            prefix.to_string()
        } else {
            format!("{prefix}/")
        };
        format!("{normalized}{url}")
    }

    pub fn resolve_remote_info_with_bases(
        &self,
        source: &PackageSource,
        api_base: &str,
        web_base: &str,
    ) -> Result<RemoteVersionInfo, String> {
        let api_base = api_base.trim_end_matches('/');
        let web_base = web_base.trim_end_matches('/');

        match source {
            PackageSource::GitHubRecipe { repo, branch, .. } => {
                let resolved_branch = if let Some(b) = branch {
                    b.clone()
                } else {
                    self.fetch_default_branch(api_base, repo)
                        .unwrap_or_else(|| "main".to_string())
                };

                let version = self
                    .fetch_branch_commit_version(api_base, repo, &resolved_branch)
                    .unwrap_or_else(|| resolved_branch.clone());

                let zip_url = format!("{web_base}/{repo}/archive/refs/heads/{resolved_branch}.zip");
                // If branch wasn't explicit and main fails when API was unreachable, fallback happens at download time if needed.
                Ok(RemoteVersionInfo {
                    version,
                    download_url: zip_url,
                    is_zip: true,
                })
            }
            PackageSource::GitHubReleaseAsset {
                repo,
                release_tag,
                asset_pattern,
                ..
            } => {
                if let Ok(info) =
                    self.fetch_release_asset(api_base, repo, release_tag.as_deref(), asset_pattern)
                {
                    return Ok(info);
                }

                if let Some(tag) = release_tag
                    && !asset_pattern.contains('*')
                    && !asset_pattern.contains('?')
                {
                    return Ok(RemoteVersionInfo {
                        version: tag.clone(),
                        download_url: format!(
                            "{web_base}/{repo}/releases/download/{tag}/{asset_pattern}"
                        ),
                        is_zip: asset_pattern.to_lowercase().ends_with(".zip"),
                    });
                }

                Err(format!(
                    "无法从 GitHub Releases 解析 `{repo}` 的资产 `{asset_pattern}`"
                ))
            }
            PackageSource::CatalogRecipe { recipe_id, .. } => {
                Err(format!("目录配方 `:{recipe_id}` 不对应单一 GitHub 仓库"))
            }
            PackageSource::LocalImport { path, .. } => {
                Err(format!("本地导入 `{}` 不使用远端版本解析", path.display()))
            }
        }
    }

    pub fn fetch_text_optional(&self, url: &str) -> Result<Option<String>, String> {
        let target_url = Self::apply_mirror(url, &self.mirror_prefix);
        match self.api_agent.get(&target_url).call() {
            Ok(mut resp) => resp
                .body_mut()
                .read_to_string()
                .map(Some)
                .map_err(|e| format!("读取响应 {target_url} 失败：{e}")),
            Err(ureq::Error::StatusCode(404)) => Ok(None),
            Err(e) => Err(format!("请求 {target_url} 失败：{e}")),
        }
    }

    fn fetch_json(&self, url: &str) -> Result<JsonValue, String> {
        let mut resp = self
            .api_agent
            .get(url)
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(|e| format!("请求 {url} 失败：{e}"))?;
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("读取响应失败：{e}"))?;
        serde_json::from_str::<JsonValue>(&text).map_err(|e| format!("解析 JSON 响应失败：{e}"))
    }

    pub fn fetch_default_branch(&self, api_base: &str, repo: &str) -> Option<String> {
        let json = self.fetch_json(&format!("{api_base}/repos/{repo}")).ok()?;
        json.get("default_branch")
            .and_then(JsonValue::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    fn fetch_branch_commit_version(
        &self,
        api_base: &str,
        repo: &str,
        branch: &str,
    ) -> Option<String> {
        let json = self
            .fetch_json(&format!("{api_base}/repos/{repo}/commits/{branch}"))
            .ok()?;
        let sha = json.get("sha").and_then(JsonValue::as_str)?;
        let short_sha: String = sha.chars().take(7).collect();
        let date = json
            .pointer("/commit/committer/date")
            .or_else(|| json.pointer("/commit/author/date"))
            .and_then(JsonValue::as_str)
            .and_then(|s| s.get(..10));
        Some(match date {
            Some(d) => format!("{d} ({short_sha})"),
            None => short_sha,
        })
    }

    fn fetch_release_asset(
        &self,
        api_base: &str,
        repo: &str,
        release_tag: Option<&str>,
        asset_pattern: &str,
    ) -> Result<RemoteVersionInfo, String> {
        let pat = glob::Pattern::new(asset_pattern)
            .map_err(|e| format!("无效的资产匹配模式 `{asset_pattern}`：{e}"))?;

        let release = if let Some(tag) = release_tag {
            self.fetch_json(&format!("{api_base}/repos/{repo}/releases/tags/{tag}"))?
        } else {
            match self.fetch_json(&format!("{api_base}/repos/{repo}/releases/latest")) {
                Ok(rel) if find_matching_asset(&rel, &pat).is_some() => rel,
                _ => {
                    let list =
                        self.fetch_json(&format!("{api_base}/repos/{repo}/releases?per_page=10"))?;
                    let arr = list
                        .as_array()
                        .ok_or_else(|| "GitHub Releases 返回格式异常".to_string())?;
                    arr.iter()
                        .find(|rel| find_matching_asset(rel, &pat).is_some())
                        .cloned()
                        .ok_or_else(|| format!("未找到匹配 `{asset_pattern}` 的 Release 资产"))?
                }
            }
        };

        let (asset_name, download_url, updated_at) = find_matching_asset(&release, &pat)
            .ok_or_else(|| format!("Release 中未找到匹配 `{asset_pattern}` 的资产"))?;
        let tag_name = release
            .get("tag_name")
            .and_then(JsonValue::as_str)
            .unwrap_or("release");
        let date = updated_at.as_deref().and_then(|s| s.get(..10));
        let version = match date {
            Some(d) => format!("{tag_name} ({d})"),
            None => tag_name.to_string(),
        };

        Ok(RemoteVersionInfo {
            version,
            download_url,
            is_zip: asset_name.to_lowercase().ends_with(".zip"),
        })
    }

    pub fn download_file_streaming(
        &self,
        url: &str,
        dest: &Path,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), PackageError> {
        if cancel.is_cancelled() {
            return Err(PackageError::Cancelled);
        }
        let target_url = Self::apply_mirror(url, &self.mirror_prefix);
        let mut resp = self
            .download_agent
            .get(&target_url)
            .call()
            .map_err(|e| PackageError::Message(format!("下载 {target_url} 失败：{e}")))?;

        let total_bytes = resp.body().content_length();
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| PackageError::Message(format!("创建下载目录失败：{e}")))?;
        }
        let mut out = File::create(dest)
            .map_err(|e| PackageError::Message(format!("创建临时文件失败：{e}")))?;

        let mut reader = resp.body_mut().as_reader();
        let mut buf = [0u8; 32 * 1024];
        let mut downloaded: u64 = 0;
        let mut last_emit = Instant::now();
        let mut last_bytes: u64 = 0;

        on_progress(0, total_bytes);

        loop {
            if cancel.is_cancelled() {
                drop(out);
                let _ = fs::remove_file(dest);
                return Err(PackageError::Cancelled);
            }
            let n = reader
                .read(&mut buf)
                .map_err(|e| PackageError::Message(format!("读取下载流失败：{e}")))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .map_err(|e| PackageError::Message(format!("写入临时文件失败：{e}")))?;
            downloaded += n as u64;

            if downloaded - last_bytes >= 64 * 1024
                || last_emit.elapsed() >= Duration::from_millis(80)
            {
                on_progress(downloaded, total_bytes);
                last_bytes = downloaded;
                last_emit = Instant::now();
            }
        }
        out.flush()
            .map_err(|e| PackageError::Message(format!("刷新临时文件失败：{e}")))?;
        on_progress(downloaded, total_bytes);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn download_repo_archive_with_fallback(
        &self,
        web_base: &str,
        repo: &str,
        explicit_branch_or_tag: Option<&str>,
        primary_url: &str,
        dest: &Path,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), PackageError> {
        let web_base = web_base.trim_end_matches('/');
        let mut candidates = vec![primary_url.to_string()];
        if let Some(ref_name) = explicit_branch_or_tag {
            let tag_url = format!("{web_base}/{repo}/archive/refs/tags/{ref_name}.zip");
            let generic_url = format!("{web_base}/{repo}/archive/{ref_name}.zip");
            if !candidates.contains(&tag_url) {
                candidates.push(tag_url);
            }
            if !candidates.contains(&generic_url) {
                candidates.push(generic_url);
            }
        } else {
            let master_url = format!("{web_base}/{repo}/archive/refs/heads/master.zip");
            if !candidates.contains(&master_url) {
                candidates.push(master_url);
            }
        }

        let mut last_err = None;
        for url in candidates {
            if cancel.is_cancelled() {
                return Err(PackageError::Cancelled);
            }
            match self.download_file_streaming(&url, dest, cancel, on_progress) {
                Ok(()) => return Ok(()),
                Err(PackageError::Cancelled) => return Err(PackageError::Cancelled),
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err
            .unwrap_or_else(|| PackageError::Message(format!("下载仓库 `{repo}` 压缩包失败"))))
    }

    pub fn extract_zip_to_staging(
        zip_path: &Path,
        staging_dir: &Path,
        strip_top_level: bool,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<(), PackageError> {
        Self::extract_zip_to_staging_smart(
            zip_path,
            staging_dir,
            strip_top_level,
            false,
            cancel,
            on_progress,
        )
    }

    pub fn extract_zip_to_staging_smart(
        zip_path: &Path,
        staging_dir: &Path,
        strip_top_level: bool,
        preserve_rime_subdirs: bool,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<(), PackageError> {
        let file = File::open(zip_path)
            .map_err(|e| PackageError::Message(format!("打开压缩包失败：{e}")))?;
        let mut archive = zip::ZipArchive::new(file)
            .map_err(|e| PackageError::Message(format!("解析 ZIP 压缩包失败：{e}")))?;

        let total = archive.len();
        let common_prefix = if strip_top_level {
            detect_common_top_prefix(&archive, preserve_rime_subdirs)
        } else {
            None
        };

        fs::create_dir_all(staging_dir)
            .map_err(|e| PackageError::Message(format!("创建解压目录失败：{e}")))?;

        let mut created_dirs: HashSet<PathBuf> = HashSet::new();
        created_dirs.insert(staging_dir.to_path_buf());
        let mut copy_buf = vec![0u8; 64 * 1024];

        for idx in 0..total {
            if cancel.is_cancelled() {
                return Err(PackageError::Cancelled);
            }
            let mut entry = archive
                .by_index(idx)
                .map_err(|e| PackageError::Message(format!("读取 ZIP 条目失败：{e}")))?;

            if entry.is_symlink() {
                continue;
            }
            let Some(enclosed) = entry.enclosed_name() else {
                continue;
            };
            let rel_raw = enclosed.to_string_lossy().replace('\\', "/");
            let trimmed = if let Some(prefix) = &common_prefix {
                rel_raw
                    .strip_prefix(prefix)
                    .unwrap_or(&rel_raw)
                    .trim_start_matches('/')
            } else {
                rel_raw.trim_start_matches('/')
            };
            if trimmed.is_empty() {
                continue;
            }
            let Ok(safe_rel) = normalize_rel_path(trimmed) else {
                continue;
            };
            let dest = staging_dir.join(&safe_rel);
            if entry.is_dir() {
                if created_dirs.insert(dest.clone()) {
                    fs::create_dir_all(&dest)
                        .map_err(|e| PackageError::Message(format!("创建目录失败：{e}")))?;
                }
                continue;
            }
            if let Some(parent) = dest.parent() {
                let parent_buf = parent.to_path_buf();
                if created_dirs.insert(parent_buf) {
                    fs::create_dir_all(parent)
                        .map_err(|e| PackageError::Message(format!("创建父目录失败：{e}")))?;
                }
            }
            let mut out = File::create(&dest)
                .map_err(|e| PackageError::Message(format!("创建解压文件失败：{e}")))?;
            loop {
                let n = entry
                    .read(&mut copy_buf)
                    .map_err(|e| PackageError::Message(format!("解压文件失败：{e}")))?;
                if n == 0 {
                    break;
                }
                out.write_all(&copy_buf[..n])
                    .map_err(|e| PackageError::Message(format!("写入解压文件失败：{e}")))?;
            }

            if idx % 20 == 0 || idx + 1 == total {
                on_progress(idx + 1, total);
            }
        }
        Ok(())
    }
}

fn find_matching_asset(
    release: &JsonValue,
    pattern: &glob::Pattern,
) -> Option<(String, String, Option<String>)> {
    let assets = release.get("assets")?.as_array()?;
    for asset in assets {
        let name = asset.get("name").and_then(JsonValue::as_str)?;
        if pattern.matches(name) {
            let url = asset
                .get("browser_download_url")
                .and_then(JsonValue::as_str)?
                .to_string();
            let updated_at = asset
                .get("updated_at")
                .and_then(JsonValue::as_str)
                .map(str::to_string);
            return Some((name.to_string(), url, updated_at));
        }
    }
    None
}

fn is_known_rime_subdir(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "cn_dicts" | "en_dicts" | "dicts" | "rime_dicts" | "opencc" | "lua" | "others" | "recipes"
    )
}

fn detect_common_top_prefix(
    archive: &zip::ZipArchive<File>,
    preserve_rime_subdirs: bool,
) -> Option<String> {
    let mut prefix: Option<String> = None;
    for raw_name in archive.file_names() {
        let rel = raw_name.replace('\\', "/");
        let trimmed = rel.trim_start_matches('/');
        if trimmed.is_empty() || trimmed.starts_with("../") || trimmed == ".." {
            continue;
        }
        let Some(first) = trimmed.split('/').next().map(str::trim) else {
            continue;
        };
        if first.is_empty() {
            continue;
        }
        if !trimmed.contains('/') {
            return None;
        }
        if preserve_rime_subdirs && is_known_rime_subdir(first) {
            return None;
        }
        let candidate = format!("{first}/");
        match &prefix {
            None => prefix = Some(candidate),
            Some(existing) if existing != &candidate => return None,
            _ => {}
        }
    }
    prefix
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    #[test]
    fn applies_mirror_only_to_github_web_and_raw() {
        assert_eq!(
            ArchiveFetcher::apply_mirror(
                "https://github.com/iDvel/rime-ice/archive/refs/heads/main.zip",
                "https://ghfast.top"
            ),
            "https://ghfast.top/https://github.com/iDvel/rime-ice/archive/refs/heads/main.zip"
        );
        assert_eq!(
            ArchiveFetcher::apply_mirror(
                "https://raw.githubusercontent.com/a/b/main/x",
                "https://gh-proxy.com/"
            ),
            "https://gh-proxy.com/https://raw.githubusercontent.com/a/b/main/x"
        );
        assert_eq!(
            ArchiveFetcher::apply_mirror(
                "https://api.github.com/repos/iDvel/rime-ice",
                "https://ghfast.top"
            ),
            "https://api.github.com/repos/iDvel/rime-ice"
        );
        assert_eq!(
            ArchiveFetcher::apply_mirror("https://github.com/iDvel/rime-ice", ""),
            "https://github.com/iDvel/rime-ice"
        );
    }

    #[test]
    fn blocks_zip_slip_and_strips_common_top_dir() {
        let tmp = std::env::temp_dir().join("rime_desktop_zip_slip_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let zip_path = tmp.join("evil.zip");
        let staging = tmp.join("staging");
        let escape_target = tmp.join("escaped.txt");

        {
            let f = File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = SimpleFileOptions::default();
            zw.start_file("repo-main/rime_ice.schema.yaml", opts)
                .unwrap();
            zw.write_all(b"schema:\n  schema_id: rime_ice\n").unwrap();
            zw.start_file("../escaped.txt", opts).unwrap();
            zw.write_all(b"evil").unwrap();
            zw.finish().unwrap();
        }

        let cancel = CancelToken::new();
        ArchiveFetcher::extract_zip_to_staging(&zip_path, &staging, true, &cancel, &mut |_, _| {})
            .unwrap();

        assert!(staging.join("rime_ice.schema.yaml").is_file());
        assert!(!escape_target.exists());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn preserves_known_rime_top_subdir_when_extracting_local_zip() {
        let tmp = std::env::temp_dir().join("rime_desktop_zip_preserve_subdir_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let zip_path = tmp.join("dicts.zip");
        let staging = tmp.join("staging");

        {
            let f = File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = SimpleFileOptions::default();
            zw.start_file("cn_dicts/base.dict.yaml", opts).unwrap();
            zw.write_all(b"name: base\n").unwrap();
            zw.finish().unwrap();
        }

        let cancel = CancelToken::new();
        ArchiveFetcher::extract_zip_to_staging_smart(
            &zip_path,
            &staging,
            true,
            true,
            &cancel,
            &mut |_, _| {},
        )
        .unwrap();

        assert!(staging.join("cn_dicts/base.dict.yaml").is_file());
        let _ = fs::remove_dir_all(&tmp);
    }
}
