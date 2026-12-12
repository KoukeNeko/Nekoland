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
        (
            question.to_string(),
            consequence.to_string(),
            action.to_string(),
            command,
        )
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
    if let [op, caller] = arguments.as_slice() {
        if op == "agent-window" {
            return agent_window(caller);
        }
    }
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
        let (command, refused, weak, running, answered) = (
            command.clone(),
            refused.clone(),
            weak.clone(),
            running.clone(),
            answered.clone(),
        );
        // Waited for away from the dialog, so that emptying a large trash leaves it drawn.
        std::thread::spawn(move || {
            let failure = match std::process::Command::new(&command[0])
                .args(&command[1..])
                .output()
            {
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
    stderr
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("未知的錯誤")
        .trim()
        .to_string()
}

// GTK can keep the first row selected even when asked to clear it. Reserve
// row zero for the prompt so every real selection has a distinct position.
fn choice_index(position: u32, count: usize) -> Option<usize> {
    let index = position.checked_sub(1)? as usize;
    (index < count).then_some(index)
}

/// Keep the alert the same size when a different window is picked.
fn window_preview(picker: &adw::ComboRow, choices: Vec<(String, String)>) -> gtk::Overlay {
    use adw::prelude::*;
    use gtk::{gdk, gio, glib};

    let icon = gtk::Image::from_icon_name("window-new-symbolic");
    let frame = gtk::Overlay::builder()
        .child(&icon)
        .width_request(88)
        .height_request(56)
        .margin_top(8)
        .margin_bottom(8)
        .overflow(gtk::Overflow::Hidden)
        .build();
    let preview = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Contain)
        .build();
    frame.add_overlay(&preview);
    picker.connect_selected_notify(move |picker| {
        preview.set_paintable(None::<&gdk::Texture>);
        icon.set_opacity(1.0);
        let selected = picker.selected();
        let Some(index) = choice_index(selected, choices.len()) else {
            return;
        };
        let id = choices[index].0.clone();
        let current = picker.downgrade();
        let shot = preview.clone();
        let fallback = icon.clone();
        glib::spawn_future_local(async move {
            let out = gio::spawn_blocking(move || {
                std::process::Command::new("grim")
                    .args(["-T", &id, "-s", "0.2", "-t", "png", "-"])
                    .output()
            })
            .await;
            if let Ok(Ok(out)) = out {
                if out.status.success() && current.upgrade().is_some_and(|p| p.selected() == selected) {
                    if let Ok(texture) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(out.stdout)) {
                        fallback.set_opacity(0.0);
                        shot.set_paintable(Some(&texture));
                    }
                }
            }
        });
    });
    frame
}

/// Give long window names room to wrap.
fn window_labels() -> gtk::SignalListItemFactory {
    use gtk::prelude::*;
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let label = gtk::Label::builder()
            .xalign(0.0)
            .width_chars(24)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        item.downcast_ref::<gtk::ListItem>()
            .unwrap()
            .set_child(Some(&label));
    });
    factory.connect_bind(|_, item| {
        let row = item.downcast_ref::<gtk::ListItem>().unwrap();
        let label = row.child().and_downcast::<gtk::Label>().unwrap();
        let window = row.item().and_downcast::<gtk::StringObject>().unwrap();
        label.set_label(&window.string());
    });
    factory
}

/// A local, deny-by-default picker. Only its index and the checked rights go back.
fn agent_window(caller: &str) -> Result<(), Box<dyn std::error::Error>> {
    use adw::prelude::*;
    use gtk::glib;
    use nekoland_ui::alert;

    let choices: Vec<(String, String)> = serde_json::from_reader(std::io::stdin().lock())?;
    glib::set_prgname(Some("nekoland-confirm"));
    adw::init()?;
    let dialog = adw::AlertDialog::new(
        Some(&format!("允許「{caller}」在背景操作視窗嗎？")),
        Some("僅限本次連線，最長 10 分鐘。\n可隨時從隱私面板撤銷授權。"),
    );
    dialog.set_title("背景操作授權");
    dialog.add_responses(&[("deny", "拒絕"), ("grant", "允許這次")]);
    dialog.set_default_response(Some("deny"));
    dialog.set_close_response("deny");
    dialog.set_response_enabled("grant", false);

    let count = choices.len();
    let labels: Vec<_> = std::iter::once("請選擇視窗")
        .chain(choices.iter().map(|(_, label)| label.as_str()))
        .collect();
    let picker = adw::ComboRow::builder()
        .title("視窗")
        .list_factory(&window_labels())
        .use_markup(false)
        .use_subtitle(true)
        .subtitle_lines(2)
        .selected(0)
        .build();
    picker.set_model(Some(&gtk::StringList::new(&labels)));
    picker.add_prefix(&window_preview(&picker, choices));
    let fields = gtk::Box::new(gtk::Orientation::Vertical, 12);
    fields.append(&alert::form(&[picker.upcast_ref()]));
    let rights = alert::form(&[]);
    let switches = [
        "讀取介面文字與控制項",
        "操作按鈕",
        "填寫文字",
        "擷取整個視窗畫面",
        "模擬鍵盤與滑鼠（包括送出）",
    ]
    .map(|label| adw::SwitchRow::builder().title(label).build());
    switches[0].set_active(true);
    switches[2].set_subtitle("應用程式可能自動提交");
    for row in &switches {
        rights.append(row);
    }
    fields.append(&rights);
    dialog.set_extra_child(Some(&fields));

    let weak = dialog.downgrade();
    picker.connect_selected_notify(move |p| {
        if let Some(dialog) = weak.upgrade() {
            dialog.set_response_enabled("grant", choice_index(p.selected(), count).is_some());
        }
    });
    if count == 1 {
        picker.set_selected(1);
    }
    for row in &switches[1..3] {
        let inspect = switches[0].downgrade();
        row.connect_active_notify(move |row| {
            if let Some(inspect) = inspect.upgrade().filter(|_| row.is_active()) {
                inspect.set_active(true);
            }
        });
    }
    let invoke = switches[1].clone();
    let edit = switches[2].clone();
    switches[0].connect_active_notify(move |row| {
        if !row.is_active() {
            invoke.set_active(false);
            edit.set_active(false);
        }
    });

    dialog.connect_response(Some("grant"), move |_, _| {
        let Some(index) = choice_index(picker.selected(), count) else {
            return;
        };
        let [inspect, invoke, edit, capture, input] = switches.each_ref().map(adw::SwitchRow::is_active);
        let rights = common::agent::Rights {
            inspect,
            invoke,
            edit,
            capture,
            input,
        };
        let _ = serde_json::to_writer(std::io::stdout().lock(), &(index, rights));
    });
    let main_loop = glib::MainLoop::new(None, false);
    let quit = main_loop.clone();
    dialog.connect_closed(move |_| quit.quit());
    dialog.present(None::<&gtk::Widget>);
    main_loop.run();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{choice_index, reason};

    #[test]
    fn only_real_window_rows_map_to_the_original_choices() {
        assert_eq!(choice_index(0, 1), None);
        assert_eq!(choice_index(1, 0), None);
        assert_eq!(choice_index(1, 1), Some(0));
        assert_eq!(choice_index(1, 2), Some(0));
        assert_eq!(choice_index(2, 2), Some(1));
        assert_eq!(choice_index(3, 2), None);
        assert_eq!(choice_index(gtk::INVALID_LIST_POSITION, 2), None);
    }

    #[test]
    fn a_blocked_restart_says_to_wait() {
        let stderr = "Call to Reboot failed: Operation denied due to active block inhibitor\n";
        assert!(reason(stderr).contains("請稍後再試"));
        assert_eq!(
            reason("first\nCall failed: Access denied\n\n"),
            "Call failed: Access denied"
        );
    }
}
