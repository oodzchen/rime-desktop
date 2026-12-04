use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

const QUICK_EXIT_POLL_INTERVAL: Duration = Duration::from_millis(25);
const QUICK_EXIT_POLL_STEPS: usize = 20;

/// Validates that `raw` is a clean `http://` or `https://` URL with a non-empty host.
pub(crate) fn validate_http_url(raw: &str) -> Result<&str, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("链接地址为空，无法打开。".to_string());
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("链接地址包含非法空白或控制字符：{trimmed}"));
    }

    let after_scheme = if trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("https://") {
        &trimmed[8..]
    } else if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("http://") {
        &trimmed[7..]
    } else {
        return Err(format!("仅支持打开 http/https 链接：{trimmed}"));
    };

    if after_scheme.is_empty() || after_scheme.starts_with(['/', '?', '#']) {
        return Err(format!("链接地址缺少有效主机名：{trimmed}"));
    }

    Ok(trimmed)
}

#[cfg(any(target_os = "linux", test))]
fn parse_portal_scheme_supported_output(stdout: &str) -> bool {
    let trimmed = stdout.trim();
    trimmed == "b true" || trimmed == "(true,)" || trimmed.starts_with("(true,")
}

#[cfg(any(target_os = "linux", test))]
fn gvariant_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            _ => out.push(ch),
        }
    }
    out.push('\'');
    out
}

fn read_captured_stderr(child: &mut std::process::Child) -> String {
    let mut buf = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut buf);
    }
    buf.trim().to_string()
}

fn spawn_and_check_quick_exit(cmd: &mut Command, label: &str) -> Result<(), String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("无法启动 {label}：{err}"))?;

    for _ in 0..QUICK_EXIT_POLL_STEPS {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                let stderr = read_captured_stderr(&mut child);
                if stderr.is_empty() {
                    return Err(format!("{label} 退出异常（{status}）"));
                }
                return Err(format!("{label} 退出异常（{status}）：{stderr}"));
            }
            Ok(None) => std::thread::sleep(QUICK_EXIT_POLL_INTERVAL),
            Err(err) => return Err(format!("检查 {label} 运行状态失败：{err}")),
        }
    }

    // Reap still-running launcher helpers on a background thread to avoid zombie processes on Unix.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(target_os = "linux")]
fn run_portal_busctl(method: &str, args: &[&str]) -> Result<String, (bool, String)> {
    let mut cmd = Command::new("busctl");
    cmd.args([
        "--user",
        "--timeout=5",
        "call",
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.OpenURI",
        method,
    ])
    .args(args)
    .stdin(Stdio::null());

    match cmd.output() {
        Ok(out) if out.status.success() => {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        }
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let detail = if err.is_empty() {
                format!("busctl {method} 退出异常（{}）", out.status)
            } else {
                format!("busctl {method} 失败：{err}")
            };
            Err((false, detail))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Err((true, "未找到 busctl 命令".to_string()))
        }
        Err(err) => Err((false, format!("执行 busctl {method} 失败：{err}"))),
    }
}

#[cfg(target_os = "linux")]
fn run_portal_gdbus(method: &str, args: &[&str]) -> Result<String, String> {
    let fq_method = format!("org.freedesktop.portal.OpenURI.{method}");
    let out = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--timeout",
            "5",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
            "--method",
            &fq_method,
        ])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("执行 gdbus {method} 失败：{err}"))?;

    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if err.is_empty() {
            Err(format!("gdbus {method} 退出异常（{}）", out.status))
        } else {
            Err(format!("gdbus {method} 失败：{err}"))
        }
    }
}

#[cfg(target_os = "linux")]
fn try_xdg_portal_open_uri(url: &str) -> Result<(), String> {
    let scheme = if url.len() >= 8 && url[..8].eq_ignore_ascii_case("https://") {
        "https"
    } else {
        "http"
    };

    let (use_gdbus, supported_out) =
        match run_portal_busctl("SchemeSupported", &["sa{sv}", scheme, "0"]) {
            Ok(out) => (false, out),
            Err((true, _)) => (true, run_portal_gdbus("SchemeSupported", &[scheme, "{}"])?),
            Err((false, err)) => return Err(err),
        };

    if !parse_portal_scheme_supported_output(&supported_out) {
        return Err(format!("XDG Portal 不支持 {scheme} 协议处理器"));
    }

    if use_gdbus {
        let url_lit = gvariant_string_literal(url);
        run_portal_gdbus("OpenURI", &["", &url_lit, "{}"])?;
    } else {
        run_portal_busctl("OpenURI", &["ssa{sv}", "", url, "0"]).map_err(|(_, e)| e)?;
    }

    Ok(())
}

fn open_with_webbrowser_crate(url: &str) -> Result<(), String> {
    let opts = webbrowser::BrowserOptions::new()
        .with_suppress_output(true)
        .to_owned();
    webbrowser::open_browser_with_options(webbrowser::Browser::Default, url, &opts)
        .map_err(|err| format!("webbrowser 打开失败：{err}"))
}

/// Open a web URL in the OS default browser using standard OS integrations first,
/// verifying quick-exit errors and falling back safely across platforms.
pub fn open_url_in_browser(url: &str) -> Result<(), String> {
    let url = validate_http_url(url)?;

    #[cfg(target_os = "linux")]
    {
        let mut errors = Vec::new();
        let has_browser_env = std::env::var("BROWSER")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);

        if !has_browser_env {
            match try_xdg_portal_open_uri(url) {
                Ok(()) => return Ok(()),
                Err(err) => errors.push(format!("XDG Portal：{err}")),
            }
        }

        match open_with_webbrowser_crate(url) {
            Ok(()) => return Ok(()),
            Err(err) => errors.push(err),
        }

        for (prog, args, label) in [
            ("gio", &["open", url][..], "gio open"),
            ("xdg-open", &[url][..], "xdg-open"),
        ] {
            let mut cmd = Command::new(prog);
            cmd.args(args);
            match spawn_and_check_quick_exit(&mut cmd, label) {
                Ok(()) => return Ok(()),
                Err(err) => errors.push(err),
            }
        }

        Err(format!(
            "无法在系统默认浏览器中打开 {url}（{}）",
            errors.join("；")
        ))
    }

    #[cfg(target_os = "macos")]
    {
        let mut errors = Vec::new();
        match open_with_webbrowser_crate(url) {
            Ok(()) => return Ok(()),
            Err(err) => errors.push(err),
        }

        let mut cmd = Command::new("open");
        cmd.args(["--", url]);
        match spawn_and_check_quick_exit(&mut cmd, "open") {
            Ok(()) => Ok(()),
            Err(err) => {
                errors.push(err);
                Err(format!(
                    "无法在系统默认浏览器中打开 {url}（{}）",
                    errors.join("；")
                ))
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;

        let mut errors = Vec::new();
        match open_with_webbrowser_crate(url) {
            Ok(()) => return Ok(()),
            Err(err) => errors.push(err),
        }

        let mut cmd = Command::new("rundll32.exe");
        cmd.args(["url.dll,FileProtocolHandler", url]);
        cmd.creation_flags(0x0800_0000);
        match spawn_and_check_quick_exit(&mut cmd, "rundll32") {
            Ok(()) => Ok(()),
            Err(err) => {
                errors.push(err);
                Err(format!(
                    "无法在系统默认浏览器中打开 {url}（{}）",
                    errors.join("；")
                ))
            }
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        open_with_webbrowser_crate(url).map_err(|err| format!("无法在浏览器中打开 {url}：{err}"))
    }
}

/// Open a configuration file in the OS default editor/viewer without leaking zombie processes.
pub fn open_file_in_default_editor(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let mut errors = Vec::new();
        let mut xdg_cmd = Command::new("xdg-open");
        xdg_cmd.arg(path);
        match spawn_and_check_quick_exit(&mut xdg_cmd, "xdg-open") {
            Ok(()) => return Ok(()),
            Err(err) => errors.push(err),
        }

        let mut gio_cmd = Command::new("gio");
        gio_cmd.arg("open").arg(path);
        match spawn_and_check_quick_exit(&mut gio_cmd, "gio open") {
            Ok(()) => Ok(()),
            Err(err) => {
                errors.push(err);
                Err(format!(
                    "无法用系统默认编辑器打开 {}（{}）",
                    path.display(),
                    errors.join("；")
                ))
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        cmd.arg(path);
        spawn_and_check_quick_exit(&mut cmd, "open")
            .map_err(|err| format!("无法用系统默认编辑器打开 {}：{err}", path.display()))
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;

        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "start", ""]).arg(path);
        cmd.creation_flags(0x0800_0000);
        match spawn_and_check_quick_exit(&mut cmd, "cmd start") {
            Ok(()) => Ok(()),
            Err(first_err) => {
                let mut exp = Command::new("explorer.exe");
                exp.arg(path);
                exp.creation_flags(0x0800_0000);
                spawn_and_check_quick_exit(&mut exp, "explorer.exe").map_err(|second_err| {
                    format!(
                        "无法用系统默认编辑器打开 {}（{first_err}；{second_err}）",
                        path.display()
                    )
                })
            }
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Err(format!("当前系统不支持打开文件：{}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_http_url_accepts_valid_and_rejects_unsafe() {
        assert_eq!(
            validate_http_url("  https://github.com/oodzchen/rime-desktop  ").unwrap(),
            "https://github.com/oodzchen/rime-desktop"
        );
        assert_eq!(
            validate_http_url("http://example.com/a?b=1&c=2").unwrap(),
            "http://example.com/a?b=1&c=2"
        );
        assert_eq!(
            validate_http_url("HTTPS://github.com/iDvel/rime-ice").unwrap(),
            "HTTPS://github.com/iDvel/rime-ice"
        );

        for invalid in [
            "",
            "   ",
            "ftp://example.com/file",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://",
            "http://",
            "https:///path-only",
            "https://?query=only",
            "https://#frag",
            "https://example.com/bad url",
            "https://example.com/\nfoo",
        ] {
            assert!(
                validate_http_url(invalid).is_err(),
                "expected invalid URL to be rejected: {invalid:?}"
            );
        }
    }

    #[test]
    fn parse_portal_scheme_supported_recognizes_busctl_and_gdbus() {
        assert!(parse_portal_scheme_supported_output("b true\n"));
        assert!(parse_portal_scheme_supported_output("(true,)\n"));
        assert!(!parse_portal_scheme_supported_output("b false\n"));
        assert!(!parse_portal_scheme_supported_output("(false,)\n"));
        assert!(!parse_portal_scheme_supported_output(""));
    }

    #[test]
    fn gvariant_string_literal_escapes_quotes_and_backslashes() {
        assert_eq!(
            gvariant_string_literal("https://github.com/oodzchen/rime-desktop"),
            "'https://github.com/oodzchen/rime-desktop'"
        );
        assert_eq!(gvariant_string_literal(r"a'b\c"), r"'a\'b\\c'");
    }
}
