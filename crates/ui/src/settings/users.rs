//! Settings' 使用者 page: the person logged in, with their name, picture and password and
//! whether the first console logs them in by itself, and the computer's other people, added,
//! made administrators and removed, through the system's own tools as root.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::{alert, as_root, group};

/// Where systemd takes the first console's login from, as install.sh starts Nekoland there.
const AUTOLOGIN: &str = "/etc/systemd/system/getty@tty1.service.d/nekoland-autologin.conf";
/// What data/themes/plymouth/install-splash.sh adds only with autologin: without it they would hide
/// the first console's login prompt behind the splash.
const SPLASH_DROPINS: &str = "/etc/systemd/system/plymouth-quit.service.d/nekoland.conf \
    /etc/systemd/system/plymouth-quit-wait.service.d/nekoland.conf \
    /etc/systemd/system/getty@tty1.service.d/nekoland-splash.conf";
/// The group whose members sudo lets administer the computer, as Ubuntu has it.
const ADMINS: &str = "sudo";

/// Someone who can log in, as /etc/passwd and /etc/group have them.
#[derive(Clone, Debug, PartialEq)]
struct Person {
    login: String,
    name: String,
    admin: bool,
}

#[derive(Default)]
struct UsersPage {
    groups: RefCell<Vec<adw::PreferencesGroup>>,
}

/// The people of `passwd`: the accounts people get, from uid 1000, that have a shell to log
/// in with; the rest are the system's own.
fn people_in(passwd: &str, groups: &str) -> Vec<Person> {
    let admins: Vec<&str> = groups
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{ADMINS}:")))
        .and_then(|rest| rest.splitn(3, ':').nth(2))
        .map(|members| members.split(',').filter(|member| !member.is_empty()).collect())
        .unwrap_or_default();
    passwd
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(':').collect();
            let [login, _, uid, _, gecos, _, shell] = fields[..] else {
                return None;
            };
            let uid: u32 = uid.parse().ok()?;
            let can_log_in = !shell.ends_with("nologin") && !shell.ends_with("false");
            ((1000..60000).contains(&uid) && can_log_in).then(|| Person {
                login: login.to_string(),
                // GECOS holds the full name first, then the room and telephones nobody fills in.
                name: Some(gecos.split(',').next().unwrap_or_default())
                    .filter(|name| !name.is_empty())
                    .unwrap_or(login)
                    .to_string(),
                admin: admins.contains(&login),
            })
        })
        .collect()
}

fn people() -> Vec<Person> {
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    people_in(&read("/etc/passwd"), &read("/etc/group"))
}

/// A login name useradd takes and other programs agree on.
fn is_login_name(login: &str) -> bool {
    let mut chars = login.chars();
    login.len() <= 32
        && chars.next().is_some_and(|first| first.is_ascii_lowercase() || first == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn picture() -> PathBuf {
    glib::home_dir().join(".face")
}

/// greetd's configuration, Nekoland's login window's where scripts/install-login-window.sh wrote
/// it: then greetd's initial session is the autologin, not getty's.
const GREETD: &str = "/etc/greetd/config.toml";

fn greetd_config() -> Option<String> {
    std::fs::read_to_string(GREETD).ok().filter(|text| text.starts_with("# Nekoland"))
}

/// Who greetd's `config` logs in by itself as it starts.
fn greetd_autologin(config: &str) -> Option<&str> {
    let (_, initial) = config.split_once("[initial_session]")?;
    initial.lines().find_map(|line| line.strip_prefix("user = \"")?.strip_suffix('"'))
}

/// Root's script that sets greetd's initial session to log `$1` in, or none without `$1`.
/// Logged in by itself, a session that ended locked starts locked (data/programs/nekoland-session).
const WRITE_GREETD_AUTOLOGIN: &str = "sed -i '/^\\[initial_session\\]/,$d' /etc/greetd/config.toml && \
    if [ -n \"${1:-}\" ]; then printf '[initial_session]\\ncommand = \"/usr/local/bin/nekoland-session --automatic\"\\nuser = \"%s\"\\n' \"$1\" >> /etc/greetd/config.toml; fi";

fn logs_in_by_itself(login: &str) -> bool {
    if let Some(config) = greetd_config() {
        return greetd_autologin(&config) == Some(login);
    }
    // Unquoted too, as drop-ins written before the quoting have it, until install.sh's
    // --autologin-refresh writes them again.
    let forms = [Some(login.to_string()), unit_sh_word(login)];
    std::fs::read_to_string(AUTOLOGIN)
        .is_ok_and(|text| forms.iter().flatten().any(|form| text.contains(&format!("--autologin {form} "))))
}

/// Where the compositor marks the session at the computer that ended locked, as src/lock.rs
/// has it.
fn locked_marker() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map_or_else(|| glib::home_dir().join(".local/state"), PathBuf::from)
        .join("nekoland/locked")
}

/// Where the compositor marks it a second time, in a folder of the person's own, as
/// src/lock.rs has it: a home folder encrypted until login hides the first mark from root, and
/// so from getty, until then.
const SYSTEM_STATE: &str = "/var/lib/nekoland";

/// `text` as one word of the shell line inside the unit's double quotes: single-quoted for sh,
/// then escaped for systemd, which reads `\` and `"` as escapes, `%` as a specifier and `$` as
/// a variable before sh gets the line. None with a control character, which the line, a
/// single one in the unit, cannot hold.
fn unit_sh_word(text: &str) -> Option<String> {
    if text.chars().any(char::is_control) {
        return None;
    }
    let sh = format!("'{}'", text.replace('\'', "'\\''"));
    Some(sh.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('$', "$$"))
}

/// The first console's login as a drop-in for getty@tty1: `login` logged in by itself, but
/// for a session that ended locked, marked at `marker` or in `SYSTEM_STATE`, which asks for
/// the password instead. Logged in by itself, Ctrl+C held through the shell's startup files
/// would leave a prompt that can take the mark away, and the lock with it. None for a
/// relative `marker`, or a name or path the unit's line cannot hold.
fn autologin_dropin(login: &str, marker: &str) -> Option<String> {
    if !marker.starts_with('/') {
        return None;
    }
    let (home, system, login) =
        (unit_sh_word(marker)?, unit_sh_word(&format!("{SYSTEM_STATE}/{login}/locked"))?, unit_sh_word(login)?);
    Some(format!(
        // systemd puts in ${TERM}, as it does the stock unit's $TERM. With the boot splash,
        // plymouth is only deactivated and tty1 left in graphics mode on its last frame, as
        // install-splash.sh sets up for autologin, so the password prompt quits it first to
        // bring the text console back; without plymouth running, the quit just fails. The
        // prompt has the stock unit's -o, which systemd's \\ makes `-p -- \u` for agetty.
        "[Service]\nExecStart=\nExecStart=-/bin/sh -c \"if [ -e {home} ] || [ -e {system} ]; \
         then /usr/bin/plymouth quit 2>/dev/null; exec /sbin/agetty -o '-p -- \\\\u' --noclear %I ${{TERM}}; fi; \
         exec /sbin/agetty --autologin {login} --noclear %I ${{TERM}}\"\n"
    ))
}

/// Root's script that writes the drop-in, given on its input, for login `$1`, making the
/// person's folder in `SYSTEM_STATE` first, theirs alone, for the compositor to mark in.
fn write_autologin() -> String {
    format!(
        "install -d -m 755 {SYSTEM_STATE} && install -d -m 700 \"{SYSTEM_STATE}/$1\" && chown -- \"$1:\" \"{SYSTEM_STATE}/$1\" \
         && mkdir -p \"$(dirname {AUTOLOGIN})\" && cat > {AUTOLOGIN} && systemctl daemon-reload"
    )
}

/// `nekoland-settings --autologin-refresh LOGIN MARKER`, run as root: see `refresh_autologin`.
pub(crate) const AUTOLOGIN_FLAG: &str = "--autologin-refresh";

/// As root, run by install.sh: writes the first console's login again as `autologin_dropin`
/// has it now where it logs `login` in by itself, `marker` being theirs from `locked_marker`.
/// A drop-in from an older Nekoland would log in a session that ended locked until 自動登入
/// was turned off and on again. Another person's, or none, is left as it is.
pub(crate) fn refresh_autologin(login: Option<&str>, marker: Option<&str>) -> glib::ExitCode {
    use std::io::Write;
    let (Some(login), Some(marker)) = (login, marker) else {
        eprintln!("usage: nekoland-settings {AUTOLOGIN_FLAG} LOGIN MARKER");
        return glib::ExitCode::FAILURE;
    };
    if !logs_in_by_itself(login) {
        return glib::ExitCode::SUCCESS;
    }
    let Some(dropin) = autologin_dropin(login, marker) else {
        eprintln!("{AUTOLOGIN_FLAG}: {login} or {marker} cannot be written into the unit");
        return glib::ExitCode::FAILURE;
    };
    let written = std::process::Command::new("sh")
        .arg("-c")
        .arg(write_autologin())
        .args(["sh", login])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            // Dropped once written, which ends sh's input for cat.
            if let Some(mut input) = child.stdin.take() {
                input.write_all(dropin.as_bytes())?;
            }
            child.wait()
        });
    match written {
        Ok(status) if status.success() => glib::ExitCode::SUCCESS,
        done => {
            eprintln!("{AUTOLOGIN_FLAG}: {done:?}");
            glib::ExitCode::FAILURE
        }
    }
}

pub fn users_page() -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let shown = Rc::new(UsersPage::default());
    fill(&page, &shown);
    page
}

fn fill(page: &adw::PreferencesPage, shown: &Rc<UsersPage>) {
    for old in shown.groups.take() {
        page.remove(&old);
    }
    let me = glib::user_name().to_string_lossy().into_owned();
    let everyone = people();
    let refresh: Rc<dyn Fn()> = {
        let (page, shown) = (page.downgrade(), shown.clone());
        Rc::new(move || {
            if let Some(page) = page.upgrade() {
                fill(&page, &shown);
            }
        })
    };

    let mine = group("");
    let person = everyone.iter().find(|person| person.login == me).cloned().unwrap_or_else(|| Person {
        login: me.clone(),
        name: me.clone(),
        admin: false,
    });
    let avatar = adw::Avatar::new(64, Some(&person.name), true);
    if let Ok(texture) = gdk::Texture::from_filename(picture()) {
        avatar.set_custom_image(Some(&texture));
    }
    let header = adw::ActionRow::builder()
        .title(person.name.as_str())
        .subtitle(if person.admin { format!("{} · 管理員", person.login) } else { person.login.clone() })
        .use_markup(false)
        .build();
    header.add_prefix(&avatar);
    let choose = gtk::Button::builder()
        .label("選擇圖片⋯")
        .valign(gtk::Align::Center)
        .build();
    choose.connect_clicked(glib::clone!(
        #[strong]
        refresh,
        move |button| choose_picture(button, refresh.clone())
    ));
    header.add_suffix(&choose);
    mine.add(&header);
    mine.add(&name_row(page, &me, &person.name, &refresh));
    mine.add(&password_row(page, &me));
    mine.add(&pin_row(page, refresh.clone()));
    mine.add(&automatic_row(page, &me, &refresh));
    page.add(&mine);

    let others = group("其他使用者");
    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("新增使用者")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    add.connect_clicked(glib::clone!(
        #[strong]
        refresh,
        #[weak]
        page,
        move |_| add_person(&page, refresh.clone())
    ));
    others.set_header_suffix(Some(&add));
    let rest: Vec<&Person> = everyone.iter().filter(|person| person.login != me).collect();
    if rest.is_empty() {
        others.add(&adw::ActionRow::builder().title("沒有其他使用者").css_classes(["dim-label"]).build());
    }
    for person in rest {
        others.add(&other_row(page, person, refresh.clone()));
    }
    page.add(&others);
    shown.groups.replace(vec![mine, others]);
}

/// Tells that a change needing the administrator's password did not happen.
fn failed(page: &adw::PreferencesPage, title: &str) {
    alert::notice(page, title, Some("請確認密碼正確後再試一次。"));
}

/// The row that changes the person's full name, `name` now.
fn name_row(page: &adw::PreferencesPage, me: &str, name: &str, refresh: &Rc<dyn Fn()>) -> adw::EntryRow {
    let me = me.to_owned();
    let name = adw::EntryRow::builder().title("全名").text(name).show_apply_button(true).build();
    name.connect_apply(glib::clone!(
        #[strong]
        refresh,
        #[strong]
        me,
        #[weak]
        page,
        move |row| {
            let typed = row.text().trim().to_string();
            // A colon or a comma would end the field in /etc/passwd.
            if typed.is_empty() || typed.contains([':', ',', '\n']) {
                return alert::notice(&page, "無法使用這個名稱", Some("名稱不能是空白，也不能有冒號或逗號。"));
            }
            let refresh = refresh.clone();
            as_root("變更全名", &["usermod", "-c", &typed, &me], None, move |worked| {
                if !worked {
                    failed(&page, "無法變更全名");
                }
                refresh();
            });
        }
    ));
    name
}

/// The row that changes the person's password, and the login keyring's with it.
fn password_row(page: &adw::PreferencesPage, me: &str) -> adw::ActionRow {
    let me = me.to_owned();
    let password = adw::ActionRow::builder().title("密碼").build();
    let change = gtk::Button::builder().label("變更⋯").valign(gtk::Align::Center).build();
    change.connect_clicked(glib::clone!(
        #[strong]
        me,
        #[weak]
        page,
        move |_| {
            let me = me.clone();
            let parent = page.clone();
            ask_passwords(&parent, "變更密碼", "變更", true, Rc::new(|| {}), move |current, typed| {
                let new = typed.clone();
                as_root("變更密碼", &["chpasswd"], Some(format!("{me}:{typed}\n")), move |worked| {
                    if !worked {
                        return failed(&page, "無法變更密碼");
                    }
                    // Logging in unlocks the keyring only while their passwords are the same.
                    glib::spawn_future_local(async move {
                        if let Err(err) = crate::secrets::change_login_password(&current, &new).await {
                            eprintln!("login keyring's password not changed: {err}");
                            let why = "鑰匙圈的密碼和輸入的目前密碼不同，登入時不會自動解鎖。";
                            alert::notice(&page, "鑰匙圈密碼未變更", Some(why));
                        }
                    });
                });
            });
        }
    ));
    password.add_suffix(&change);
    password
}

/// The switch that has the person logged in without asking, the session locked at once.
fn automatic_row(page: &adw::PreferencesPage, me: &str, refresh: &Rc<dyn Fn()>) -> adw::SwitchRow {
    let me = me.to_owned();
    let automatic = adw::SwitchRow::builder()
        .title("自動登入")
        .active(logs_in_by_itself(&me))
        .build();
    automatic.connect_active_notify(glib::clone!(
        #[strong]
        refresh,
        #[strong]
        me,
        #[weak]
        page,
        move |row| {
            row.set_sensitive(false);
            let refresh = refresh.clone();
            let then = move |worked: bool| {
                if !worked {
                    failed(&page, "無法變更自動登入");
                }
                refresh();
            };
            if greetd_config().is_some() {
                // In the TOML string the name is written into.
                if me.chars().any(|c| c == '"' || c == '\\' || c.is_control()) {
                    return then(false);
                }
                let login = if row.is_active() { me.as_str() } else { "" };
                let title = if row.is_active() { "開啟自動登入" } else { "關閉自動登入" };
                as_root(title, &["sh", "-c", WRITE_GREETD_AUTOLOGIN, "sh", login], None, then);
            } else if row.is_active() {
                let marker = locked_marker();
                let Some(dropin) = marker.to_str().and_then(|marker| autologin_dropin(&me, marker)) else {
                    eprintln!("autologin: {me} or {} cannot be written into the unit", marker.display());
                    return then(false);
                };
                // The drop-in is handed to sh on its input and the name as an argument, never
                // put into the script.
                as_root("開啟自動登入", &["sh", "-c", &write_autologin(), "sh", &me], Some(dropin), then);
            } else {
                // The person's folder in SYSTEM_STATE goes with it, and the shared one once empty:
                // rmdir leaves a folder with anything else in it.
                let script = format!(
                    "rm -f {AUTOLOGIN} {SPLASH_DROPINS} && systemctl daemon-reload && \
                     {{ rm -f -- \"{SYSTEM_STATE}/$1/locked\"; rmdir -- \"{SYSTEM_STATE}/$1\" {SYSTEM_STATE} 2>/dev/null; true; }}"
                );
                as_root("關閉自動登入", &["sh", "-c", &script, "sh", &me], None, then);
            }
        }
    ));
    automatic
}

fn other_row(page: &adw::PreferencesPage, person: &Person, refresh: Rc<dyn Fn()>) -> adw::ExpanderRow {
    let row = adw::ExpanderRow::builder()
        .title(person.name.as_str())
        .subtitle(person.login.as_str())
        .use_markup(false)
        .build();
    row.add_prefix(&adw::Avatar::new(32, Some(&person.name), true));
    let admin = adw::SwitchRow::builder().title("管理員").active(person.admin).build();
    let login = person.login.clone();
    admin.connect_active_notify(glib::clone!(
        #[strong]
        refresh,
        #[strong]
        login,
        #[weak]
        page,
        move |row| {
            row.set_sensitive(false);
            let verb = if row.is_active() { "-a" } else { "-d" };
            let refresh = refresh.clone();
            as_root("變更管理員", &["gpasswd", verb, &login, ADMINS], None, move |worked| {
                if !worked {
                    alert::notice(&page, "無法變更管理員", Some("請確認密碼正確後再試一次。"));
                }
                refresh();
            });
        }
    ));
    row.add_row(&admin);
    let remove = adw::ActionRow::builder().title("刪除使用者").activatable(true).build();
    remove.add_css_class("error");
    let name = person.name.clone();
    remove.connect_activated(glib::clone!(
        #[weak]
        page,
        move |_| {
            let (login, refresh) = (login.clone(), refresh.clone());
            let parent = page.clone();
            alert::confirm(
                &parent,
                &format!("刪除「{name}」？"),
                Some("其個人專屬檔案夾會留在 /home。"),
                "刪除",
                move || {
                    as_root("刪除使用者", &["userdel", &login], None, move |worked| {
                        if !worked {
                            alert::notice(&page, "無法刪除使用者", Some("使用者登入中時無法刪除。"));
                        }
                        refresh();
                    });
                },
            );
        }
    ));
    row.add_row(&remove);
    row
}

/// The PIN that unlocks the lock screen, kept by `nekoland-lock` hashed in the data folder.
fn pin_is_set() -> bool {
    glib::user_data_dir().join("nekoland/pin").exists()
}

/// Runs `nekoland-lock` with a command that sets or takes away the PIN, the PIN on its
/// standard input; `then` gets whether it worked.
fn lock_pin(command: &'static str, pin: Option<String>, then: impl FnOnce(bool) + 'static) {
    let mut flags = gio::SubprocessFlags::STDERR_PIPE;
    if pin.is_some() {
        flags |= gio::SubprocessFlags::STDIN_PIPE;
    }
    let child = match gio::Subprocess::newv(&["nekoland-lock".as_ref(), std::ffi::OsStr::new(command)], flags) {
        Ok(child) => child,
        Err(err) => {
            eprintln!("nekoland-lock {command}: {err}");
            return then(false);
        }
    };
    let waited = child.clone();
    child.communicate_utf8_async(pin.map(|pin| format!("{pin}\n")), gio::Cancellable::NONE, move |result| {
        let worked = result.is_ok() && waited.is_successful();
        if let Ok((_, Some(said))) = &result {
            if !said.is_empty() {
                eprintln!("nekoland-lock {command}: {}", said.trim());
            }
        }
        then(worked);
    });
}

/// PIN: digits, six at least, that unlock the lock screen as the password does; five wrong
/// ones in a lock leave only the password.
fn pin_row(page: &adw::PreferencesPage, refresh: Rc<dyn Fn()>) -> adw::ActionRow {
    let set = pin_is_set();
    let row = adw::ActionRow::builder().title("PIN").subtitle(if set { "已設定" } else { "未設定" }).build();
    let change = gtk::Button::builder()
        .label(if set { "變更⋯" } else { "設定⋯" })
        .valign(gtk::Align::Center)
        .build();
    let (parent, done) = (page.clone(), refresh.clone());
    change.connect_clicked(move |_| {
        let first = adw::PasswordEntryRow::builder().title("新 PIN").build();
        let again = adw::PasswordEntryRow::builder().title("確認 PIN").build();
        let dialog = adw::AlertDialog::new(Some(if set { "變更 PIN" } else { "設定 PIN" }), None);
        dialog.set_extra_child(Some(&alert::form(&[first.upcast_ref(), again.upcast_ref()])));
        dialog.add_responses(&[("cancel", "取消"), ("do", if set { "變更" } else { "設定" })]);
        dialog.set_response_appearance("do", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("do"));
        dialog.set_close_response("cancel");
        let (page, done) = (parent.clone(), done.clone());
        dialog.choose(&parent, gio::Cancellable::NONE, move |response| {
            if response != "do" {
                return;
            }
            let typed = first.text().to_string();
            if typed != again.text() {
                return alert::notice(&page, "PIN 不相符", Some("兩次輸入的 PIN 必須相同。"));
            }
            if typed.len() < 6 || !typed.bytes().all(|byte| byte.is_ascii_digit()) {
                return alert::notice(&page, "無法使用這個 PIN", Some("PIN 至少 6 位數字。"));
            }
            lock_pin("--set-pin", Some(typed), move |worked| {
                if worked {
                    done();
                } else {
                    alert::notice(&page, "無法設定 PIN", None);
                }
            });
        });
    });
    row.add_suffix(&change);
    if set {
        let remove = gtk::Button::builder().css_classes(["destructive-action"]).label("移除").valign(gtk::Align::Center).build();
        let (page, done) = (page.clone(), refresh);
        remove.connect_clicked(move |_| {
            let (page, done) = (page.clone(), done.clone());
            lock_pin("--clear-pin", None, move |worked| {
                if worked {
                    done();
                } else {
                    alert::notice(&page, "無法移除 PIN", None);
                }
            });
        });
        row.add_suffix(&remove);
    }
    row
}

/// Asks for a new password twice, done with `action`; `then` gets it when both are the same,
/// and `cancelled` runs when it is not given.
pub fn ask_password(
    page: &adw::PreferencesPage,
    title: &str,
    action: &str,
    cancelled: Rc<dyn Fn()>,
    then: impl FnOnce(String) + 'static,
) {
    ask_passwords(page, title, action, false, cancelled, move |_, typed| then(typed));
}

/// A new password, typed twice, and with `current` the one it replaces too, which `then` gets
/// first.
fn ask_passwords(
    page: &adw::PreferencesPage,
    title: &str,
    action: &str,
    current: bool,
    cancelled: Rc<dyn Fn()>,
    then: impl FnOnce(String, String) + 'static,
) {
    let now = adw::PasswordEntryRow::builder().title("目前的密碼").build();
    let first = adw::PasswordEntryRow::builder().title("新密碼").build();
    let again = adw::PasswordEntryRow::builder().title("確認密碼").build();
    let alert = adw::AlertDialog::new(Some(title), None);
    let mut rows: Vec<&gtk::Widget> = vec![first.upcast_ref(), again.upcast_ref()];
    if current {
        rows.insert(0, now.upcast_ref());
    }
    alert.set_extra_child(Some(&alert::form(&rows)));
    alert.add_responses(&[("cancel", "取消"), ("do", action)]);
    alert.set_response_appearance("do", adw::ResponseAppearance::Suggested);
    alert.set_default_response(Some("do"));
    alert.set_close_response("cancel");
    let page = page.clone();
    alert.choose(&page.clone(), gio::Cancellable::NONE, move |response| {
        if response != "do" {
            return cancelled();
        }
        let typed = first.text().to_string();
        if typed.is_empty() || typed != again.text() || typed.contains('\n') {
            cancelled();
            return alert::notice(&page, "密碼不相符", Some("兩次輸入的密碼必須相同，且不能是空白。"));
        }
        then(now.text().to_string(), typed);
    });
}

fn add_person(page: &adw::PreferencesPage, refresh: Rc<dyn Fn()>) {
    let name = adw::EntryRow::builder().title("全名").build();
    let login = adw::EntryRow::builder().title("帳號名稱").build();
    let first = adw::PasswordEntryRow::builder().title("密碼").build();
    let again = adw::PasswordEntryRow::builder().title("確認密碼").build();
    let admin = adw::SwitchRow::builder().title("管理員").build();
    // The login name follows the full name until it is typed into itself.
    let typed_login = Rc::new(std::cell::Cell::new(false));
    name.connect_changed(glib::clone!(
        #[strong]
        typed_login,
        #[weak]
        login,
        move |name| {
            if !typed_login.get() {
                let suggested: String = name
                    .text()
                    .to_lowercase()
                    .chars()
                    .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                    .collect();
                login.set_text(&suggested);
            }
        }
    ));
    login.connect_changed(glib::clone!(
        #[strong]
        typed_login,
        #[weak]
        name,
        move |login| {
            let suggested: String = name.text().to_lowercase().chars().filter(char::is_ascii_alphanumeric).collect();
            typed_login.set(login.text() != suggested);
        }
    ));
    let alert = adw::AlertDialog::new(Some("新增使用者"), None);
    alert.set_extra_child(Some(&alert::form(&[
        name.upcast_ref(),
        login.upcast_ref(),
        first.upcast_ref(),
        again.upcast_ref(),
        admin.upcast_ref(),
    ])));
    alert.add_responses(&[("cancel", "取消"), ("do", "新增")]);
    alert.set_response_appearance("do", adw::ResponseAppearance::Suggested);
    alert.set_close_response("cancel");
    let page = page.clone();
    alert.choose(&page.clone(), gio::Cancellable::NONE, move |response| {
        if response != "do" {
            return;
        }
        let (full, account, typed) = (name.text().trim().to_string(), login.text().to_string(), first.text().to_string());
        if !is_login_name(&account) {
            return alert::notice(&page, "無法使用這個帳號名稱", Some("請以小寫英文字母開頭，只用小寫英文字母、數字、- 和 _。"));
        }
        if full.contains([':', ',', '\n']) {
            return alert::notice(&page, "無法使用這個名稱", Some("名稱不能有冒號或逗號。"));
        }
        if typed.is_empty() || typed != again.text() || typed.contains('\n') {
            return alert::notice(&page, "密碼不相符", Some("兩次輸入的密碼必須相同，且不能是空白。"));
        }
        // One sudo for all of it; the password comes on stdin, never on a command line.
        let script = "useradd -m -s /bin/bash -c \"$1\" \"$2\" && IFS= read -r password && printf '%s:%s\\n' \"$2\" \"$password\" | chpasswd && { [ \"$3\" = no ] || usermod -aG sudo \"$2\"; }";
        let made_admin = if admin.is_active() { "yes" } else { "no" };
        let refresh = refresh.clone();
        let page = page.clone();
        as_root(
            "新增使用者",
            &["sh", "-c", script, "sh", &full, &account, made_admin],
            Some(format!("{typed}\n")),
            move |worked| {
                if !worked {
                    alert::notice(&page, "無法新增使用者", Some("這個帳號名稱可能已有人使用。"));
                }
                refresh();
            },
        );
    });
}

fn choose_picture(button: &gtk::Button, refresh: Rc<dyn Fn()>) {
    let images = gtk::FileFilter::new();
    images.set_name(Some("圖片"));
    images.add_pixbuf_formats();
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&images);
    let dialog = gtk::FileDialog::builder().title("選擇圖片").filters(&filters).build();
    let window = button.root().and_downcast::<gtk::Window>();
    let button = button.clone();
    dialog.open(window.as_ref(), gio::Cancellable::NONE, move |chosen| {
        let path = match chosen.map(|file| file.path()) {
            Ok(Some(path)) => path,
            Ok(None) => return eprintln!("picture: the file chosen has no local path"),
            Err(err) if err.matches(gtk::DialogError::Dismissed) => return,
            Err(err) => return eprintln!("picture: {err}"),
        };
        // A square of it, as small as an avatar is ever drawn, so ~/.face stays light.
        let saved = gtk::gdk_pixbuf::Pixbuf::from_file(&path).map_err(|err| err.to_string()).and_then(|image| {
            let side = image.width().min(image.height());
            let square = image.new_subpixbuf((image.width() - side) / 2, (image.height() - side) / 2, side, side);
            let small = square
                .scale_simple(256, 256, gtk::gdk_pixbuf::InterpType::Bilinear)
                .ok_or("could not scale it")?;
            small.savev(picture(), "png", &[]).map_err(|err| err.to_string())
        });
        if let Err(err) = saved {
            eprintln!("picture {}: {err}", path.display());
            return alert::notice(&button, "無法使用這張圖片", None);
        }
        share_picture();
        refresh();
    });
}

/// Hands ~/.face to AccountsService, which keeps a copy the login window can read: it cannot
/// look into a home folder. Its own picture anyone may set without a password.
fn share_picture() {
    glib::spawn_future_local(async {
        let shared: Result<(), glib::Error> = async {
            let bus = gio::bus_get_future(gio::BusType::System).await?;
            let call = |path: String, interface: &'static str, method: &'static str, arg: String| {
                bus.call_future(
                    Some("org.freedesktop.Accounts"),
                    &path,
                    interface,
                    method,
                    Some(&(arg,).to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    10_000,
                )
            };
            let login = glib::user_name().to_string_lossy().into_owned();
            let found = call("/org/freedesktop/Accounts".into(), "org.freedesktop.Accounts", "FindUserByName", login).await?;
            let user = found.child_value(0).str().unwrap_or_default().to_owned();
            let face = picture().to_string_lossy().into_owned();
            call(user, "org.freedesktop.Accounts.User", "SetIconFile", face).await?;
            Ok(())
        }
        .await;
        if let Err(err) = shared {
            eprintln!("picture: AccountsService did not take it: {err}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_are_those_who_log_in() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\n\
            syslog:x:104:110::/home/syslog:/usr/sbin/nologin\n\
            neko:x:1000:1000:Neko Cat,,,:/home/neko:/bin/bash\n\
            guest:x:1001:1001::/home/guest:/bin/bash\n\
            nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\n";
        let groups = "sudo:x:27:neko\nneko:x:1000:\n";
        assert_eq!(
            people_in(passwd, groups),
            [
                Person { login: "neko".into(), name: "Neko Cat".into(), admin: true },
                Person { login: "guest".into(), name: "guest".into(), admin: false },
            ]
        );
    }

    #[test]
    fn greetd_autologin_is_read() {
        let without = "# Nekoland\n[terminal]\nvt = 1\n\n[default_session]\ncommand = \"/usr/local/bin/nekoland-greeter\"\nuser = \"_greetd\"\n";
        assert_eq!(greetd_autologin(without), None);
        let with = format!("{without}\n[initial_session]\ncommand = \"/usr/local/bin/nekoland-session --automatic\"\nuser = \"neko\"\n");
        assert_eq!(greetd_autologin(&with), Some("neko"));
    }

    #[test]
    fn login_names_are_checked() {
        assert!(is_login_name("neko"));
        assert!(is_login_name("_svc-2"));
        assert!(!is_login_name("Neko"));
        assert!(!is_login_name("2neko"));
        assert!(!is_login_name("ne ko"));
        assert!(!is_login_name(""));
    }

    #[test]
    fn a_session_that_ended_locked_is_not_logged_in_by_itself() {
        let dropin = autologin_dropin("neko", "/home/neko/.local/state/nekoland/locked").expect("a plain name and path");
        // systemd takes the \\ to one backslash, as the stock unit's -o '-p -- \\u'.
        assert!(dropin.contains(
            "if [ -e '/home/neko/.local/state/nekoland/locked' ] || [ -e '/var/lib/nekoland/neko/locked' ]; \
             then /usr/bin/plymouth quit 2>/dev/null; exec /sbin/agetty -o '-p -- \\\\u' --noclear %I ${TERM}; fi;"
        ));
        // As logs_in_by_itself and data/themes/plymouth/install-splash.sh look for it.
        assert!(dropin.contains("--autologin 'neko' "));
        let dropin = autologin_dropin("ne.Ko", "/home/ne ko/.local/state/nekoland/locked").expect("a name and path quoted");
        assert!(dropin.contains("[ -e '/home/ne ko/.local/state/nekoland/locked' ] || [ -e '/var/lib/nekoland/ne.Ko/locked' ]"));
        assert!(dropin.contains("--autologin 'ne.Ko' "));
        // Kept from sh by its quotes and from systemd by its own escapes: \\, \", %% and $$.
        let dropin = autologin_dropin("neko", "/home/neko/$(reboot)/100%\"'\\/locked").expect("a path quoted");
        assert!(dropin.contains(r#"[ -e '/home/neko/$$(reboot)/100%%\"'\\''\\/locked' ]"#));
        assert!(autologin_dropin("neko", "relative/locked").is_none());
        assert!(autologin_dropin("neko", "/home/neko/\nlocked").is_none());
        assert!(autologin_dropin("ne\0ko", "/home/neko/locked").is_none());
    }
}
