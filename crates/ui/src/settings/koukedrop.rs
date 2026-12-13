//! KoukeDrop, as the Mac's AirDrop under 一般 › AirDrop 與接力: who may find this computer and
//! which devices it trades files with. owly's radio service picks the Wi-Fi card it reaches
//! iPhones, iPads and Macs through.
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

/// Whether koukedrop.toml has `key` on: `airdrop` and `quickshare` are, until turned off.
fn flag_of(text: &str, key: &str) -> bool {
    let table = text.parse::<toml::Table>().unwrap_or_default();
    table.get(key).and_then(toml::Value::as_bool).unwrap_or(true)
}

/// koukedrop.toml with `key` set to `value` and the rest kept.
fn with_value(text: &str, key: &str, value: toml::Value) -> String {
    let mut table = text.parse::<toml::Table>().unwrap_or_default();
    table.insert(key.into(), value);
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
/// running: `lan` is Quick Share alone, over the network; why Apple's devices are out of reach
/// is under 網卡.
fn radio_text(state: Option<&State>) -> &'static str {
    match state.map(|state| state.radio.as_str()) {
        None => "KoukeDrop 沒有在執行",
        Some("awdl") => "可與 iPhone、iPad、Mac 及 Android 裝置互傳",
        Some("lan") => "只能與 Android 裝置互傳",
        Some("simulated") => "模擬模式",
        Some(_) => "找不到支援的網卡",
    }
}

/// What `owly doctor --json` says of the Wi-Fi card AirDrop borrows: its name with what its
/// mode asks of Wi-Fi, and the first thing in the way of AirDrop, owly's own words.
fn card_text(report: &serde_json::Value) -> (Option<(String, &'static str)>, Option<String>) {
    let need = match report["mode"].as_str() {
        Some("shared") => Some("借用時仍連著 Wi-Fi，路由器要在頻道 6、44 或 149"),
        Some("concurrent") => Some("借用時仍連著 Wi-Fi，不限頻道"),
        Some("exclusive" | "active-monitor") => Some("借用時會暫時斷開 Wi-Fi"),
        _ => None,
    };
    let card = report["station"].as_str().zip(need).map(|(station, need)| {
        let name = match report["driver"].as_str() {
            Some(driver) => format!("{station}（{driver}）"),
            None => station.to_string(),
        };
        (name, need)
    });
    let blocked = report["missing"][0]["say"].as_str().map(str::to_string);
    (card, blocked)
}

/// Fills the 網卡 group from `owly doctor`, which asks owlyd, off the main loop.
fn show_card(group: &adw::PreferencesGroup, card: &adw::ActionRow, blocked: &adw::ActionRow) {
    let argv = ["owly", "doctor", "--json"].map(std::ffi::OsStr::new);
    let child = match gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE) {
        Ok(child) => child,
        Err(err) => {
            eprintln!("owly doctor: {err}");
            group.set_visible(false);
            return;
        }
    };
    let (group, card, blocked) = (group.downgrade(), card.downgrade(), blocked.downgrade());
    glib::spawn_future_local(async move {
        let report = match child.communicate_utf8_future(None).await {
            Ok((text, _)) => serde_json::from_str(text.as_deref().unwrap_or_default()).unwrap_or_default(),
            Err(err) => {
                eprintln!("owly doctor: {err}");
                serde_json::Value::Null
            }
        };
        let (Some(group), Some(card), Some(blocked)) = (group.upgrade(), card.upgrade(), blocked.upgrade()) else {
            return;
        };
        let (named, reason) = card_text(&report);
        card.set_visible(named.is_some());
        if let Some((name, need)) = named {
            card.set_title(&name);
            card.set_subtitle(need);
        }
        blocked.set_visible(reason.is_some());
        blocked.set_subtitle(&reason.unwrap_or_default());
        group.set_visible(card.is_visible() || blocked.is_visible());
    });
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
            "KoukeDrop 只在找裝置或允許被探索時借用這台電腦的 Wi-Fi 網卡，直接連到附近的 iPhone、iPad 與 Mac。",
        )
        .build();
    let airdrop = adw::SwitchRow::builder().title("與 iPhone、iPad、Mac 互傳").build();
    apple.add(&airdrop);
    page.add(&apple);

    let android = adw::PreferencesGroup::new();
    let quickshare = adw::SwitchRow::builder()
        .title("與 Android 裝置互傳（Quick Share）")
        .subtitle("經由這台電腦連著的網路，不需另外的網卡")
        .build();
    android.add(&quickshare);
    page.add(&android);

    let card_group = adw::PreferencesGroup::builder().title("Wi-Fi 網卡").visible(false).build();
    let card = adw::ActionRow::new();
    let blocked = adw::ActionRow::builder().title("無法與 iPhone、iPad、Mac 互傳").build();
    card_group.add(&card);
    card_group.add(&blocked);
    page.add(&card_group);

    // Set while the rows are made to show what is, not changed by the person.
    let showing = Rc::new(Cell::new(false));
    let show: Rc<dyn Fn()> = Rc::new(glib::clone!(
        #[weak]
        discovery,
        #[weak]
        status,
        #[weak]
        airdrop,
        #[weak]
        quickshare,
        #[strong]
        showing,
        move || {
            let state = std::fs::read_to_string(state_path()).ok().map(|text| read_state(&text));
            let config = std::fs::read_to_string(config_path()).unwrap_or_default();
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
            airdrop.set_active(flag_of(&config, "airdrop"));
            quickshare.set_active(flag_of(&config, "quickshare"));
            showing.set(false);
        }
    ));
    show();
    show_card(&card_group, &card, &blocked);
    page.connect_map(glib::clone!(
        #[weak]
        card_group,
        #[weak]
        card,
        #[weak]
        blocked,
        move |_| show_card(&card_group, &card, &blocked)
    ));
    // Shown again, what changed meanwhile: 所有人 running out, the radio found or lost.
    page.connect_map(glib::clone!(
        #[strong]
        show,
        move |_| show()
    ));
    let changed = Rows { discovery, airdrop, quickshare };
    connect_rows(&changed, &showing, &show);
    page
}

/// The rows the person changes.
struct Rows {
    discovery: adw::ComboRow,
    airdrop: adw::SwitchRow,
    quickshare: adw::SwitchRow,
}

/// Puts each change to `rows` in effect, unless they are only `showing` what is, and shows
/// what came of it.
fn connect_rows(rows: &Rows, showing: &Rc<Cell<bool>>, show: &Rc<dyn Fn()>) {
    let Rows { discovery, airdrop, quickshare } = rows;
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
                if change_config(row, |text| with_value(text, key, on)) {
                    tell_koukedrop(&["--reload"]);
                }
                show();
            }
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_way_to_trade_is_on_until_turned_off() {
        assert!(flag_of("", "airdrop") && flag_of("", "quickshare"));
        let off = with_value("simulate = true\n", "quickshare", toml::Value::Boolean(false));
        assert!(!flag_of(&off, "quickshare") && flag_of(&off, "airdrop"));
        assert!(off.contains("simulate = true"));
        // A file that does not read starts over rather than failing.
        assert!(!flag_of(&with_value("not toml [", "airdrop", toml::Value::Boolean(false)), "airdrop"));
    }

    #[test]
    fn the_state_reads_each_line_it_knows() {
        let state = read_state("mode=everyone\nuntil=1765400000\nradio=simulated\nother=1\n");
        assert_eq!(state, State { mode: "everyone".into(), until: 1_765_400_000, radio: "simulated".into() });
        assert_eq!(radio_text(Some(&state)), "模擬模式");
        assert_eq!(radio_text(Some(&read_state("radio=lan"))), "只能與 Android 裝置互傳");
        assert_eq!(radio_text(Some(&read_state("mode=off\nradio=none\n"))), "找不到支援的網卡");
        assert_eq!(radio_text(None), "KoukeDrop 沒有在執行");
    }

    #[test]
    fn the_card_says_what_its_mode_needs_and_what_is_in_the_way() {
        let report = serde_json::json!({
            "station": "wlp9s0", "driver": "mt7925e", "mode": "shared",
            "missing": [{"id": "radio", "say": "Wrong channel."}, {"id": "backend", "say": "Later."}]
        });
        assert_eq!(
            card_text(&report),
            (Some(("wlp9s0（mt7925e）".into(), "借用時仍連著 Wi-Fi，路由器要在頻道 6、44 或 149")), Some("Wrong channel.".into()))
        );
        let ready = serde_json::json!({"station": "wlan0", "mode": "exclusive", "missing": []});
        assert_eq!(card_text(&ready), (Some(("wlan0".into(), "借用時會暫時斷開 Wi-Fi")), None));
        // No card at all: only why.
        let none = serde_json::json!({"station": null, "missing": [{"id": "hardware", "say": "No Wi-Fi."}]});
        assert_eq!(card_text(&none), (None, Some("No Wi-Fi.".into())));
        assert_eq!(card_text(&serde_json::Value::Null), (None, None));
    }
}
