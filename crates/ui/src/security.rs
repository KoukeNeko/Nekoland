//! `nekoland-security`: what Ctrl+Alt+Delete brings up on Windows, over the whole screen:
//! locking, logging out, the password and the task manager, and the power button.

use adw::prelude::*;
use gtk::{gdk, glib};

use common::ipc;

const APP_ID: &str = "io.github.koukeneko.Nekoland.Security";

/// Starts `command` through the shell, as the compositor's own commands are.
fn run(command: &str) {
    if let Err(err) = std::process::Command::new("sh").arg("-c").arg(command).spawn() {
        eprintln!("nekoland-security: {command}: {err}");
    }
}

fn open(app: &adw::Application) {
    let window = gtk::ApplicationWindow::builder().application(app).title("安全選項").decorated(false).build();

    let column = gtk::Box::new(gtk::Orientation::Vertical, 4);
    column.set_halign(gtk::Align::Center);
    column.set_valign(gtk::Align::Center);
    let choice = |label: &str, then: Box<dyn Fn()>| {
        let button = gtk::Button::with_label(label);
        let window = window.clone();
        button.connect_clicked(move |_| {
            then();
            window.close();
        });
        column.append(&button);
        button
    };
    let lock = choice("鎖定", Box::new(|| drop(ipc::msg("lock"))));
    choice("登出", Box::new(|| run("nekoland-confirm logout")));
    choice("變更密碼", Box::new(|| run("NEKOLAND_SETTINGS_PAGE=使用者 nekoland-settings")));
    choice("工作管理員", Box::new(|| run("nekoland-tasks")));

    let cancel = gtk::Button::builder().label("取消").halign(gtk::Align::Center).build();
    cancel.set_margin_top(24);
    cancel.connect_clicked(glib::clone!(
        #[weak]
        window,
        move |_| window.close()
    ));
    column.append(&cancel);

    // The power button, at the bottom right as Windows has it.
    let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let power = gtk::MenuButton::builder()
        .icon_name("system-shutdown-symbolic")
        .tooltip_text("電源")
        .direction(gtk::ArrowType::Up)
        .halign(gtk::Align::End)
        .valign(gtk::Align::End)
        .build();
    power.set_margin_end(24);
    power.set_margin_bottom(24);
    let popover = gtk::Popover::builder().child(&menu).build();
    for (label, then) in [
        ("睡眠", Box::new(|| drop(ipc::msg("sleep"))) as Box<dyn Fn()>),
        ("關機", Box::new(|| run("nekoland-confirm shutdown"))),
        ("重新開機", Box::new(|| run("nekoland-confirm restart"))),
    ] {
        let item = gtk::Button::builder().label(label).css_classes(["flat"]).build();
        let window = window.clone();
        item.connect_clicked(move |_| {
            then();
            window.close();
        });
        menu.append(&item);
    }
    power.set_popover(Some(&popover));

    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&column));
    overlay.add_overlay(&power);
    window.set_child(Some(&overlay));

    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        window,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| {
            if key == gdk::Key::Escape {
                window.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    ));
    window.add_controller(keys);
    window.fullscreen();
    window.present();
    lock.grab_focus();
}

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| nekoland_ui::style::load());
    app.connect_activate(|app| match app.active_window() {
        Some(window) => window.present(),
        None => open(app),
    });
    app.run()
}
