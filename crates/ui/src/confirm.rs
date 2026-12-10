//! `nekoland-confirm restart|shutdown|logout|empty-trash`: asks before the commands that
//! end the session or lose files for good, then carries out the one asked about;
//! `clipboard`, whether a program may read the clipboard; and `global-shortcuts`, whether a
//! program may have the shortcuts it asked the portal for. It ends in failure unless the
//! answer was yes and what that does was done.

slint::include_modules!();

// For its look; the rest is the launcher's.
use nekoland_ui::launcher::apps;

fn describe_confirmation(
    arguments: &[String],
) -> Result<(String, String, String, Vec<String>), Box<dyn std::error::Error>> {
    let which = arguments.first().map(String::as_str).unwrap_or_default();
    let fixed = |question: &str, consequence: &str, action: &str, command: &[&str]| {
        let command = command.iter().map(ToString::to_string).collect();
        (question.to_string(), consequence.to_string(), action.to_string(), command)
    };
    let spec = match which {
        "restart" => fixed("要立即重新開機嗎？", "未儲存的變更可能會遺失。", "重新開機", &["systemctl", "reboot"]),
        "shutdown" => fixed("要立即關機嗎？", "未儲存的變更可能會遺失。", "關機", &["systemctl", "poweroff"]),
        "logout" => fixed(
            "要登出嗎？",
            "所有程式都會結束，未儲存的變更可能會遺失。",
            "登出",
            &["nekoland", "msg", "quit"],
        ),
        "empty-trash" => fixed(
            "要清空垃圾桶嗎？",
            "垃圾桶裡的項目會永久刪除，無法復原。",
            "清空垃圾桶",
            &["gio", "trash", "--empty"],
        ),
        // `clipboard NAME SETTING`: the compositor refused a program reading the clipboard in
        // the background, and gives the setting that allows it.
        "clipboard" if arguments.len() == 3 => (
            format!("要允許「{}」讀取剪貼簿嗎？", arguments[1]),
            "它可以在背景讀取之後拷貝的所有內容。".to_string(),
            "允許".to_string(),
            vec!["nekoland".into(), "msg".into(), format!("set {}", arguments[2])],
        ),
        // `global-shortcuts NAME SHORTCUTS`: what each shortcut does and its keys, a line each;
        // the compositor keeps them once it is told yes, by how this ends.
        "global-shortcuts" if arguments.len() == 3 => (
            format!("要允許「{}」使用全域快速鍵嗎？", arguments[1]),
            format!(
                "{}\n\n無論哪個視窗在前面，按下這些按鍵都會交給它。之後可以在「設定」的「鍵盤快速鍵」中更改。",
                arguments[2]
            ),
            "允許".to_string(),
            Vec::new(),
        ),
        "agent" if arguments.len() == 2 => (
            format!("要允許「{}」在背景操作視窗嗎？", arguments[1]),
            "它可以擷取視窗畫面、讀取無障礙樹，並在背景操作視窗而不會搶走你的滑鼠與鍵盤焦點。之後可以在「設定」的「隱私」中更改。".to_string(),
            "允許".to_string(),
            Vec::new(),
        ),
        other => {
            return Err(format!(
                "expected restart, shutdown, logout, empty-trash, clipboard, global-shortcuts or agent, not {other:?}"
            )
            .into())
        }
    };
    Ok(spec)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (question, consequence, action, command) = describe_confirmation(&arguments)?;

    let dialog = Confirm::new()?;
    slint::set_xdg_app_id("nekoland-confirm")?;
    dialog.set_question(question.into());
    dialog.set_consequence(consequence.into());
    dialog.set_action(action.as_str().into());
    dialog.set_glass_opacity(apps::Look::load().glass_opacity);
    dialog.on_cancelled(|| {
        let _ = slint::quit_event_loop();
    });
    let refused = format!("無法{action}");
    let weak = dialog.as_weak();
    let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let answered = done.clone();
    dialog.on_confirmed(move || {
        if running.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        // Nothing to carry out: the yes is the answer.
        if command.is_empty() {
            answered.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = slint::quit_event_loop();
            return;
        }
        let (command, refused, weak, running, answered) =
            (command.clone(), refused.clone(), weak.clone(), running.clone(), answered.clone());
        // Waited for away from the dialog, so that emptying a large trash leaves it drawn.
        std::thread::spawn(move || {
            let failure = match std::process::Command::new(&command[0]).args(&command[1..]).output() {
                Ok(output) if output.status.success() => None,
                Ok(output) => Some(reason(&String::from_utf8_lossy(&output.stderr))),
                Err(err) => Some(err.to_string()),
            };
            let _ = slint::invoke_from_event_loop(move || match failure {
                None => {
                    answered.store(true, std::sync::atomic::Ordering::SeqCst);
                    let _ = slint::quit_event_loop();
                }
                // Said where it was asked, as systemd refuses while updates are installed.
                Some(failure) => {
                    eprintln!("{}: {failure}", command.join(" "));
                    if let Some(dialog) = weak.upgrade() {
                        dialog.set_question(refused.into());
                        dialog.set_consequence(failure.into());
                    }
                    running.store(false, std::sync::atomic::Ordering::SeqCst);
                }
            });
        });
    });
    dialog.run()?;
    if !done.load(std::sync::atomic::Ordering::SeqCst) {
        std::process::exit(1);
    }
    Ok(())
}

/// Why a command failed, from what it printed: in words for what is only waited out.
fn reason(stderr: &str) -> String {
    if stderr.contains("inhibitor") {
        return "有程式正在進行不能中斷的工作，例如安裝更新。請稍後再試。".into();
    }
    stderr.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("未知的錯誤").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::reason;

    #[test]
    fn a_blocked_restart_says_to_wait() {
        let stderr = "Call to Reboot failed: Operation denied due to active block inhibitor\n";
        assert!(reason(stderr).contains("請稍後再試"));
        assert_eq!(reason("first\nCall failed: Access denied\n\n"), "Call failed: Access denied");
    }
}
