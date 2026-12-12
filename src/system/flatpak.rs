//! Check the document portal mount before launching a Flatpak.
//! A sandbox takes its graphics driver when it starts. After a host NVIDIA update, fetch
//! the extension for the driver that is loaded before a new sandbox can fall back to Mesa.

use std::{
    fs::{OpenOptions, TryLockError},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const EXTENSION: &str = "org.freedesktop.Platform.GL";

/// Dock login items keep the exported desktop entry's command. Give those the same check
/// as applications started through GIO, while the other login items start independently.
pub(crate) fn starts_app(command: &str) -> bool {
    let mut words = command.split_whitespace();
    words.next().and_then(|program| Path::new(program).file_name()) == Some("flatpak".as_ref())
        && words.next() == Some("run")
}

// An active document portal can outlive its FUSE mount. Flatpak then passes
// a missing doc/by-app/<id> source to bwrap. Repair before spawning the app,
// since GIO reports a successful spawn even when bwrap subsequently exits.
fn ensure_document_portal() {
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return;
    };
    let doc = Path::new(&runtime).join("doc");
    if doc.join("by-app").is_dir() {
        return;
    }
    // Login helpers and the compositor can launch apps in separate processes.
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(Path::new(&runtime).join("nekoland-document-portal.lock"));
    let Ok(lock) = lock else { return };
    if lock.lock().is_err() {
        return;
    }
    repair_portal(&doc, || {
        // Leave inactive services to normal D-Bus activation.
        Command::new("timeout")
            .args([
                "5s",
                "systemctl",
                "--user",
                "try-restart",
                "xdg-document-portal.service",
            ])
            .status()
            .is_ok_and(|status| status.success())
    });
}

fn repair_portal(doc: &Path, restart: impl FnOnce() -> bool) {
    let by_app = doc.join("by-app");
    if by_app.is_dir() {
        return;
    }
    if !restart() {
        tracing::warn!("could not refresh the Flatpak document portal");
    } else if by_app.is_dir() {
        tracing::info!("restored the Flatpak document portal mount");
    }
}

/// Run off the display thread, once at login and again when a Flatpak is opened.
pub(crate) fn prepare() {
    ensure_document_portal();
    let Some(drivers) = output(&["--gl-drivers"]) else {
        return;
    };
    let Some(driver) = nvidia_driver(&drivers) else {
        return;
    };
    let reference = format!("runtime/{EXTENSION}.{driver}//1.4");
    if installed(&reference)
        || output(&["list", "--app", "--columns=application"]).is_none_or(|apps| apps.trim().is_empty())
    {
        return;
    }
    let Some(scope) = ["--user", "--system"].into_iter().find(|scope| {
        output(&["remotes", scope, "--columns=name"])
            .is_some_and(|names| names.lines().any(|name| name == "flathub"))
    }) else {
        return;
    };

    let Some(directory) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) else {
        return;
    };
    let path = directory.join(format!("nekoland-flatpak-{driver}.lock"));
    let lock = match OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)
    {
        Ok(lock) => lock,
        Err(err) => {
            eprintln!("Flatpak graphics driver: {err}");
            return;
        }
    };
    match lock.try_lock() {
        Ok(()) => {}
        // A concurrent launch waits for the same attempt. After a failure a later launch can retry.
        Err(TryLockError::WouldBlock) => {
            let _ = lock.lock();
            return;
        }
        Err(TryLockError::Error(err)) => {
            eprintln!("Flatpak graphics driver: {err}");
            return;
        }
    }
    if !installed(&reference) {
        install(scope, &reference);
    }
}

fn nvidia_driver(drivers: &str) -> Option<&str> {
    drivers.lines().map(str::trim).find(|driver| {
        driver.strip_prefix("nvidia-").is_some_and(|version| {
            version
                .split('-')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        })
    })
}

fn installed(reference: &str) -> bool {
    output(&["info", "--show-ref", reference]).is_some()
}

fn output(args: &[&str]) -> Option<String> {
    let ran = Command::new("flatpak").args(args).output().ok()?;
    ran.status
        .success()
        .then(|| String::from_utf8_lossy(&ran.stdout).into_owned())
}

fn install(scope: &str, reference: &str) {
    notify(
        "正在安裝 Flatpak 的 NVIDIA 驅動",
        "安裝完成後即可使用 NVIDIA 顯示卡開啟應用程式。",
    );
    let ran = Command::new("timeout")
        .args([
            "--kill-after=5s",
            "10m",
            "flatpak",
            "install",
            scope,
            "--noninteractive",
            "-y",
            "--no-deps",
            "--no-related",
            "--no-auto-pin",
            "flathub",
            reference,
        ])
        .output();
    match ran {
        Ok(ran) if ran.status.success() || installed(reference) => {
            notify(
                "Flatpak 的 NVIDIA 驅動已就緒",
                "更新前已開啟的 Flatpak 應用程式，請完整結束後再開啟。",
            );
        }
        other => {
            let details = match other {
                Ok(ran) => format!("{} {}", ran.status, String::from_utf8_lossy(&ran.stderr).trim()),
                Err(err) => err.to_string(),
            };
            eprintln!("{reference}: {details}");
            notify(
                "無法安裝 Flatpak 的 NVIDIA 驅動",
                "稍後重新開啟應用程式可重試。詳細原因記在 Nekoland 日誌。",
            );
        }
    }
}

fn notify(title: &str, body: &str) {
    let _ = Command::new("notify-send")
        .args(["-a", "Nekoland", "-i", "video-display-symbolic", title, body])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::{nvidia_driver, starts_app};

    #[test]
    fn repairs_a_missing_portal_once_and_leaves_a_healthy_mount_alone() {
        let doc = std::env::temp_dir().join(format!("nekoland-portal-test-{}", std::process::id()));
        std::fs::create_dir(&doc).unwrap();
        super::repair_portal(&doc, || std::fs::create_dir(doc.join("by-app")).is_ok());
        assert!(doc.join("by-app").is_dir());
        super::repair_portal(&doc, || panic!("healthy mount was restarted"));
        std::fs::remove_dir(doc.join("by-app")).unwrap();
        std::fs::remove_dir(doc).unwrap();
    }

    #[test]
    fn finds_the_loaded_nvidia_version_in_flatpaks_driver_list() {
        assert_eq!(nvidia_driver("default\nhost\n"), None);
        assert_eq!(nvidia_driver("nvidia-\nnvidia-580-bad\n"), None);
        assert_eq!(
            nvidia_driver("nvidia-580-196-07\ndefault\nhost\n"),
            Some("nvidia-580-196-07")
        );
    }

    #[test]
    fn checks_flatpak_login_items_before_they_run() {
        assert!(starts_app(
            "/usr/bin/flatpak run --branch=stable org.prismlauncher.PrismLauncher"
        ));
        assert!(starts_app("flatpak run org.example.App"));
        assert!(!starts_app("flatpak update"));
        assert!(!starts_app("printf '%s' 'flatpak run org.example.App'"));
    }
}
