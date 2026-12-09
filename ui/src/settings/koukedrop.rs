//! KoukeDrop, as the Mac's AirDrop under 一般 › AirDrop 與接力: who may find this computer, which
//! devices it trades files with, and the Wi-Fi card it reaches iPhones, iPads and Macs through.
//! nekoland-koukedrop keeps what it is doing in a file under the runtime folder; its settings
//! are in koukedrop.toml, which this page alone writes.

use super::*;
use super::sunshine::text_button;

/// Who may find this computer, as nekoland-koukedrop's `--discoverable` names them; 所有人
/// lasts ten minutes there, as the Mac's does.
const DISCOVERY: [(&str, &str); 2] = [("off", "關閉"), ("everyone", "所有人（10 分鐘）")];

fn config_path() -> PathBuf {
    glib::user_config_dir().join("nekoland/koukedrop.toml")
}

fn state_path() -> PathBuf {
    glib::user_runtime_dir().join("nekoland/koukedrop")
}

/// What nekoland-koukedrop says it is doing: who may find it, until when in Unix seconds, and
/// the radio it reaches Apple's devices through (`awdl`, `simulated` or `none`).
#[derive(Debug, Default, PartialEq)]
struct State {
    mode: String,
    until: u64,
    radio: String,
}

fn read_state(text: &str) -> State {
    let mut state = State::default();
    for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
        match key.trim() {
            "mode" => state.mode = value.trim().to_string(),
            "until" => state.until = value.trim().parse().unwrap_or(0),
            "radio" => state.radio = value.trim().to_string(),
            _ => {}
        }
    }
    state
}

/// The interface koukedrop.toml names, if it names one.
fn interface_of(text: &str) -> Option<String> {
    let table = text.parse::<toml::Table>().ok()?;
    Some(table.get("interface")?.as_str()?.to_string()).filter(|name| !name.is_empty())
}

/// Whether koukedrop.toml has `key` on: `airdrop` and `quickshare` are, until turned off.
fn flag_of(text: &str, key: &str) -> bool {
    let table = text.parse::<toml::Table>().unwrap_or_default();
    table.get(key).and_then(toml::Value::as_bool).unwrap_or(true)
}

/// koukedrop.toml with `key` set to `value`, or taken out for none, and the rest kept.
fn with_value(text: &str, key: &str, value: Option<toml::Value>) -> String {
    let mut table = text.parse::<toml::Table>().unwrap_or_default();
    match value {
        Some(value) => table.insert(key.into(), value),
        None => table.remove(key),
    };
    toml::to_string(&table).unwrap_or_default()
}

/// Changes koukedrop.toml as `change` says, telling the person from `parent` if it cannot be
/// saved. Returns whether it was.
fn change_config(parent: &impl IsA<gtk::Widget>, change: impl FnOnce(&str) -> String) -> bool {
    let path = config_path();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| atomic_write::write_atomic(&path, change(&text)));
    if let Err(err) = &written {
        alert::notice(parent, "無法儲存 KoukeDrop 的設定", Some(&err.to_string()));
    }
    written.is_ok()
}

/// The Wi-Fi cards, by their interfaces' names: those a cfg80211 driver runs, which OWL can
/// put into monitor mode if the card can.
fn wifi_interfaces() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/net")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().join("phy80211").exists())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Runs nekoland-koukedrop with `args`, which hands them to the one running.
fn tell_koukedrop(args: &[&str]) {
    let program = crate::program::path("nekoland-koukedrop");
    let mut argv: Vec<&std::ffi::OsStr> = vec![program.as_os_str()];
    argv.extend(args.iter().map(std::ffi::OsStr::new));
    if let Err(err) = gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE) {
        eprintln!("nekoland-koukedrop: {err}");
    }
}

/// Whom KoukeDrop can reach, from `state`, read from a file that is missing when it is not
/// running: `lan` is Quick Share alone, over the network, with no card for Apple's devices.
fn radio_text(state: Option<&State>) -> &'static str {
    match state.map(|state| state.radio.as_str()) {
        None => "KoukeDrop 沒有在執行",
        Some("awdl") => "可與 iPhone、iPad、Mac 及 Android 裝置互傳",
        Some("lan") => "可與 Android 裝置互傳；要和 Apple 裝置互傳需要支援 AWDL 的網卡",
        Some("simulated") => "模擬模式",
        Some(_) => "找不到支援的網卡",
    }
}

pub(crate) fn koukedrop_page() -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let rows = adw::PreferencesGroup::builder()
        .title("KoukeDrop")
        .description("和附近的 iPhone、iPad、Mac 與 Android 裝置互傳檔案。")
        .build();
    let labels: Vec<&str> = DISCOVERY.iter().map(|(_, label)| *label).collect();
    let discovery = adw::ComboRow::builder()
        .title("允許這些對象探索我")
        .model(&gtk::StringList::new(&labels))
        .build();
    let open = adw::ActionRow::builder().title("打開 KoukeDrop").build();
    let open_button = text_button("打開");
    open.add_suffix(&open_button);
    open.set_activatable_widget(Some(&open_button));
    open_button.connect_clicked(|_| tell_koukedrop(&[]));
    let status = adw::ActionRow::builder().title("狀態").build();
    rows.add(&discovery);
    rows.add(&status);
    rows.add(&open);
    page.add(&rows);

    let apple = adw::PreferencesGroup::builder()
        .description(
            "KoukeDrop 用這張網卡直接連到附近的 iPhone、iPad 與 Mac。用著的時候它不能同時連上 Wi-Fi，\
             所以最好另外插一張給 KoukeDrop；網卡要能進入監聽模式才能用。",
        )
        .build();
    let airdrop = adw::SwitchRow::builder().title("與 iPhone、iPad、Mac 互傳").build();
    let interface = adw::ComboRow::builder().title("網卡").build();
    apple.add(&airdrop);
    apple.add(&interface);
    page.add(&apple);

    let android = adw::PreferencesGroup::new();
    let quickshare = adw::SwitchRow::builder()
        .title("與 Android 裝置互傳（Quick Share）")
        .subtitle("經由這台電腦連著的網路，不需另外的網卡")
        .build();
    android.add(&quickshare);
    page.add(&android);

    // Set while the rows are made to show what is, not changed by the person.
    let showing = Rc::new(Cell::new(false));
    let choices: Rc<RefCell<Vec<String>>> = Rc::default();
    let show: Rc<dyn Fn()> = Rc::new(glib::clone!(
        #[weak]
        discovery,
        #[weak]
        status,
        #[weak]
        airdrop,
        #[weak]
        interface,
        #[weak]
        quickshare,
        #[strong]
        showing,
        #[strong]
        choices,
        move || {
            let state = std::fs::read_to_string(state_path()).ok().map(|text| read_state(&text));
            let config = std::fs::read_to_string(config_path()).unwrap_or_default();
            let chosen = interface_of(&config);
            let mut names = wifi_interfaces();
            // One chosen before and not there now, unplugged, still shows as chosen.
            if let Some(name) = chosen.as_ref().filter(|name| !names.contains(name)) {
                names.push(name.clone());
            }
            showing.set(true);
            let everyone = state.as_ref().is_some_and(|state| state.mode == "everyone");
            discovery.set_selected(u32::from(everyone));
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs());
            let left = state.as_ref().map_or(0, |state| state.until.saturating_sub(now));
            discovery.set_subtitle(&if everyone && left > 0 {
                format!("還有 {} 分鐘", left.div_ceil(60))
            } else {
                String::new()
            });
            // A subtitle rather than a value at the end: the longest wording wraps.
            status.set_subtitle(radio_text(state.as_ref()));
            let apple_on = flag_of(&config, "airdrop");
            airdrop.set_active(apple_on);
            interface.set_sensitive(apple_on);
            quickshare.set_active(flag_of(&config, "quickshare"));
            let mut labels = vec!["不使用".to_string()];
            labels.extend(names.iter().cloned());
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            interface.set_model(Some(&gtk::StringList::new(&labels)));
            let at = chosen.and_then(|name| names.iter().position(|n| *n == name)).map_or(0, |i| i + 1);
            interface.set_selected(at as u32);
            *choices.borrow_mut() = names;
            showing.set(false);
        }
    ));
    show();
    // Shown again, what changed meanwhile: 所有人 running out, a card plugged in.
    page.connect_map(glib::clone!(
        #[strong]
        show,
        move |_| show()
    ));
    let changed = Rows { discovery, airdrop, quickshare, interface };
    connect_rows(&changed, &showing, &choices, &show);
    page
}

/// The rows the person changes.
struct Rows {
    discovery: adw::ComboRow,
    airdrop: adw::SwitchRow,
    quickshare: adw::SwitchRow,
    interface: adw::ComboRow,
}

/// Puts each change to `rows` in effect, unless they are only `showing` what is, and shows
/// what came of it.
fn connect_rows(rows: &Rows, showing: &Rc<Cell<bool>>, choices: &Rc<RefCell<Vec<String>>>, show: &Rc<dyn Fn()>) {
    let Rows { discovery, airdrop, quickshare, interface } = rows;
    discovery.connect_selected_notify(glib::clone!(
        #[strong]
        showing,
        #[strong]
        show,
        move |row| {
            if showing.get() {
                return;
            }
            let (mode, _) = DISCOVERY[row.selected() as usize % DISCOVERY.len()];
            tell_koukedrop(&["--discoverable", mode]);
            // It writes its state as it takes the change.
            let show = show.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || show());
        }
    ));
    for (row, key) in [(airdrop, "airdrop"), (quickshare, "quickshare")] {
        row.connect_active_notify(glib::clone!(
            #[strong]
            showing,
            #[strong]
            show,
            move |row| {
                if showing.get() {
                    return;
                }
                let on = toml::Value::Boolean(row.is_active());
                if change_config(row, |text| with_value(text, key, Some(on))) {
                    tell_koukedrop(&["--reload"]);
                }
                show();
            }
        ));
    }
    let (showing, choices, show) = (showing.clone(), choices.clone(), show.clone());
    interface.connect_selected_notify(move |row| {
        if showing.get() {
            return;
        }
        let new = (row.selected() as usize).checked_sub(1).and_then(|i| choices.borrow().get(i).cloned());
        switch_interface(row, new.as_deref(), show.clone());
    });
}

/// Writes `new` as KoukeDrop's card, moves OWL onto it from the one before, and has KoukeDrop
/// read its settings again once OWL is there.
fn switch_interface(row: &adw::ComboRow, new: Option<&str>, show: Rc<dyn Fn()>) {
    let old = std::fs::read_to_string(config_path()).ok().and_then(|text| interface_of(&text));
    if old.as_deref() == new {
        return;
    }
    let value = new.map(|name| toml::Value::String(name.into()));
    if !change_config(row, |text| with_value(text, "interface", value)) {
        show();
        return;
    }
    let unit = |name: Option<&str>| name.map(|name| format!("nekoland-owl@{name}.service")).unwrap_or_default();
    // The names go as arguments, not into the script. polkit lets the person switch these
    // units, which run OWL as root on the card.
    let script = "[ -z \"$1\" ] || systemctl disable --now \"$1\"; [ -z \"$2\" ] || systemctl enable --now \"$2\"";
    let (old_unit, new_unit) = (unit(old.as_deref()), unit(new));
    let argv = ["sh", "-c", script, "sh", &old_unit, &new_unit].map(std::ffi::OsStr::new);
    let row = row.clone();
    match gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDERR_PIPE) {
        Ok(child) => child.clone().communicate_utf8_async(None, gio::Cancellable::NONE, move |result| {
            let failed = match (&result, child.is_successful()) {
                (Ok(_), true) => None,
                (Ok((_, err)), false) => Some(err.as_ref().map(ToString::to_string).unwrap_or_default()),
                (Err(err), _) => Some(err.to_string()),
            };
            if let Some(why) = failed {
                alert::notice(&row, "無法讓 KoukeDrop 改用這張網卡", Some(why.trim()));
            }
            tell_koukedrop(&["--reload"]);
            show();
        }),
        Err(err) => {
            alert::notice(&row, "無法讓 KoukeDrop 改用這張網卡", Some(err.message()));
            show();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_is_written_and_taken_out_with_the_rest_kept() {
        let card = |name: &str| Some(toml::Value::String(name.into()));
        let text = "simulate = true\nfolder = \"~/Downloads\"\n";
        let chosen = with_value(text, "interface", card("wlan1"));
        assert_eq!(interface_of(&chosen).as_deref(), Some("wlan1"));
        assert!(chosen.contains("simulate = true") && chosen.contains("folder ="));
        let changed = with_value(&chosen, "interface", card("wlx00c0ca"));
        assert_eq!(interface_of(&changed).as_deref(), Some("wlx00c0ca"));
        let none = with_value(&changed, "interface", None);
        assert_eq!(interface_of(&none), None);
        assert!(none.contains("simulate = true"));
        // A file that does not read starts over rather than failing.
        assert_eq!(interface_of(&with_value("not toml [", "interface", card("wlan0"))).as_deref(), Some("wlan0"));
    }

    #[test]
    fn each_way_to_trade_is_on_until_turned_off() {
        assert!(flag_of("", "airdrop") && flag_of("", "quickshare"));
        let off = with_value("interface = \"wlan1\"\n", "quickshare", Some(toml::Value::Boolean(false)));
        assert!(!flag_of(&off, "quickshare") && flag_of(&off, "airdrop"));
        assert_eq!(interface_of(&off).as_deref(), Some("wlan1"));
    }

    #[test]
    fn the_state_reads_each_line_it_knows() {
        let state = read_state("mode=everyone\nuntil=1765400000\nradio=simulated\nother=1\n");
        assert_eq!(state, State { mode: "everyone".into(), until: 1_765_400_000, radio: "simulated".into() });
        assert_eq!(radio_text(Some(&state)), "模擬模式");
        assert!(radio_text(Some(&read_state("radio=lan"))).starts_with("可與 Android"));
        assert_eq!(radio_text(Some(&read_state("mode=off\nradio=none\n"))), "找不到支援的網卡");
        assert_eq!(radio_text(None), "KoukeDrop 沒有在執行");
    }
}
