use crate::core::types::{FrontendKind, RimeProfile};
use crate::core::yaml_io::parse_rime_yaml_lenient;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static DEPLOY_SYNC_GEN: AtomicU64 = AtomicU64::new(0);

/// Advances and returns the global deployment-sync generation token, cancelling older pollers.
pub fn next_deploy_generation() -> u64 {
    DEPLOY_SYNC_GEN.fetch_add(1, Ordering::SeqCst) + 1
}

/// Pre-deploy timestamps used to detect when an asynchronous Fcitx5-Rime deploy finishes.
#[derive(Debug, Clone, Default)]
pub struct DeploySnapshot {
    pub last_build_time: Option<i64>,
    pub build_schema_mtime: Option<std::time::SystemTime>,
}

/// Captures `user.yaml` `var/last_build_time` and `build/<schema>.schema.yaml` mtime before deploy.
pub fn capture_deploy_snapshot(user_dir: &Path, schema_id: &str) -> DeploySnapshot {
    DeploySnapshot {
        last_build_time: read_user_yaml_last_build_time(user_dir),
        build_schema_mtime: read_build_schema_mtime(user_dir, schema_id),
    }
}

fn read_user_yaml_mtime(user_dir: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(user_dir.join("user.yaml"))
        .ok()?
        .modified()
        .ok()
}

fn read_user_yaml_last_build_time(user_dir: &Path) -> Option<i64> {
    let raw = fs::read_to_string(user_dir.join("user.yaml")).ok()?;
    let doc = parse_rime_yaml_lenient(&raw).ok()?;
    doc.get("var")?.get("last_build_time")?.as_i64()
}

fn read_build_schema_mtime(user_dir: &Path, schema_id: &str) -> Option<std::time::SystemTime> {
    if schema_id.is_empty() {
        return None;
    }
    fs::metadata(
        user_dir
            .join("build")
            .join(format!("{schema_id}.schema.yaml")),
    )
    .ok()?
    .modified()
    .ok()
}

fn busctl_call(object: &str, iface: &str, method: &str, extra_args: &[&str]) -> Option<Output> {
    Command::new("busctl")
        .args(["--user", "call", "org.fcitx.Fcitx5", object, iface, method])
        .args(extra_args)
        .output()
        .ok()
}

fn gdbus_call(object: &str, fq_method: &str, extra_args: &[&str]) -> std::io::Result<Output> {
    Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.fcitx.Fcitx5",
            "--object-path",
            object,
            "--method",
            fq_method,
        ])
        .args(extra_args)
        .output()
}

fn call_with_gdbus_fallback(
    object: &str,
    iface: &str,
    method: &str,
    busctl_args: &[&str],
    gdbus_args: &[&str],
) {
    let ok = busctl_call(object, iface, method, busctl_args)
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !ok {
        let fq = format!("{iface}.{method}");
        let _ = gdbus_call(object, &fq, gdbus_args);
    }
}

/// Synchronously waits for an asynchronous Fcitx5-Rime deploy to complete (cancellable via
/// `expected_gen`), ensures `user.yaml` options match, and re-applies the active schema.
pub fn run_post_deploy_sync(
    profile: &RimeProfile,
    schema_id: &str,
    ascii_mode_override: Option<bool>,
    snapshot: DeploySnapshot,
    reset_runtime_switches: bool,
    expected_gen: u64,
    on_before_reset: Box<dyn FnOnce() + Send + 'static>,
) {
    if profile.frontend != FrontendKind::Fcitx5 || schema_id.is_empty() {
        return;
    }
    let user_dir = &profile.user_dir;
    let mut last_user_yaml_mtime = read_user_yaml_mtime(user_dir);

    // Phase 1: Wait until librime finishes building (up to 30s).
    let mut build_completed = false;
    for tick in 0..150 {
        if DEPLOY_SYNC_GEN.load(Ordering::SeqCst) != expected_gen {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        if DEPLOY_SYNC_GEN.load(Ordering::SeqCst) != expected_gen {
            return;
        }

        let cur_user_mtime = read_user_yaml_mtime(user_dir);
        let time_advanced = if cur_user_mtime != last_user_yaml_mtime {
            last_user_yaml_mtime = cur_user_mtime;
            let cur_build_time = read_user_yaml_last_build_time(user_dir);
            cur_build_time.is_some() && cur_build_time != snapshot.last_build_time
        } else {
            false
        };
        let cur_mtime = read_build_schema_mtime(user_dir, schema_id);
        let mtime_advanced = cur_mtime.is_some() && cur_mtime != snapshot.build_schema_mtime;
        if time_advanced || mtime_advanced {
            build_completed = true;
            break;
        }
        if tick >= 15
            && snapshot.last_build_time.is_none()
            && snapshot.build_schema_mtime.is_none()
            && fcitx5_list_has_schema(schema_id)
        {
            build_completed = true;
            break;
        }
    }

    if DEPLOY_SYNC_GEN.load(Ordering::SeqCst) != expected_gen {
        return;
    }

    // Wait for fcitx5-rime's async deploy-success notification (`updateAppOptions()` ->
    // `releaseAllSession(false)`) to finish on Fcitx5's main loop before creating a session.
    if build_completed {
        std::thread::sleep(std::time::Duration::from_millis(600));
    }
    if DEPLOY_SYNC_GEN.load(Ordering::SeqCst) != expected_gen {
        return;
    }

    // Phase 2: Re-write `user.yaml` switch options in case `finalize()` during deploy
    // flushed stale in-memory values before maintenance finished.
    on_before_reset();
    if DEPLOY_SYNC_GEN.load(Ordering::SeqCst) != expected_gen {
        return;
    }

    // Phase 3: Reset runtime state so `fcitx5-rime`'s pre-deploy `savedOptions_` cannot
    // override newly deployed defaults.
    if reset_runtime_switches && fcitx5_can_restart() {
        fcitx5_restart();
        std::thread::sleep(std::time::Duration::from_millis(500));
    }

    for _ in 0..30 {
        if DEPLOY_SYNC_GEN.load(Ordering::SeqCst) != expected_gen {
            return;
        }
        if fcitx5_list_has_schema(schema_id) {
            fcitx5_set_schema(schema_id);
            if fcitx5_get_current_schema().as_deref() == Some(schema_id) {
                if let Some(ascii) = ascii_mode_override {
                    fcitx5_set_ascii_mode(ascii);
                }
                return;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

#[allow(dead_code)]
pub fn apply_schema_after_deploy(
    profile: &RimeProfile,
    schema_id: &str,
    ascii_mode_override: Option<bool>,
    snapshot: DeploySnapshot,
    reset_runtime_switches: bool,
    on_before_reset: Box<dyn FnOnce() + Send + 'static>,
) {
    if profile.frontend != FrontendKind::Fcitx5 || schema_id.is_empty() {
        return;
    }
    let expected_gen = next_deploy_generation();
    let prof = profile.clone();
    let schema = schema_id.to_string();
    std::thread::spawn(move || {
        run_post_deploy_sync(
            &prof,
            &schema,
            ascii_mode_override,
            snapshot,
            reset_runtime_switches,
            expected_gen,
            on_before_reset,
        );
    });
}

fn fcitx5_can_restart() -> bool {
    let Some(out) = busctl_call(
        "/controller",
        "org.fcitx.Fcitx.Controller1",
        "CanRestart",
        &[],
    ) else {
        return false;
    };
    out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "b true"
}

fn fcitx5_restart() {
    call_with_gdbus_fallback(
        "/controller",
        "org.fcitx.Fcitx.Controller1",
        "Restart",
        &[],
        &[],
    );
}

pub fn fcitx5_get_current_schema() -> Option<String> {
    let out = busctl_call("/rime", "org.fcitx.Fcitx.Rime1", "GetCurrentSchema", &[])?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let first_quote = stdout.find('"')?;
    let rest = &stdout[first_quote + 1..];
    let second_quote = rest.find('"')?;
    let schema = rest[..second_quote].trim();
    if schema.is_empty() {
        None
    } else {
        Some(schema.to_string())
    }
}

fn fcitx5_list_has_schema(schema: &str) -> bool {
    let Some(out) = busctl_call("/rime", "org.fcitx.Fcitx.Rime1", "ListAllSchemas", &[]) else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout.contains(&format!("\"{schema}\""))
}

fn fcitx5_set_schema(schema: &str) {
    call_with_gdbus_fallback(
        "/rime",
        "org.fcitx.Fcitx.Rime1",
        "SetSchema",
        &["s", schema],
        &[schema],
    );
}

fn fcitx5_set_ascii_mode(ascii: bool) {
    let val_str = if ascii { "true" } else { "false" };
    call_with_gdbus_fallback(
        "/rime",
        "org.fcitx.Fcitx.Rime1",
        "SetAsciiMode",
        &["b", val_str],
        &[val_str],
    );
}

pub(super) fn trigger_fcitx5_subconfig(action: &str, label: &str) -> Result<String, String> {
    let uri = format!("fcitx://config/addon/rime/{action}");

    if let Some(out) = busctl_call(
        "/controller",
        "org.fcitx.Fcitx.Controller1",
        "SetConfig",
        &["sv", &uri, "s", ""],
    ) && out.status.success()
    {
        return Ok(format!("已通过 Fcitx5 D-Bus 触发{label}。"));
    }

    match gdbus_call(
        "/controller",
        "org.fcitx.Fcitx.Controller1.SetConfig",
        &[&uri, "<''>"],
    ) {
        Ok(out) if out.status.success() => Ok(format!("已通过 Fcitx5 D-Bus 触发{label}。")),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            Err(format!("调用 Fcitx5 D-Bus 失败：{}", stderr.trim()))
        }
        Err(err) => Err(format!("无法执行 busctl/gdbus：{err}")),
    }
}
