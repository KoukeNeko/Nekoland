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

/// owly's table of what each Wi-Fi driver does, which `/etc/owly/drivers.toml` is read over.
const PACKAGED_DRIVERS: &str = include_str!("../../../../third_party/owly/crates/owly-radio/drivers.toml");
const DRIVERS: &str = "/etc/owly/drivers.toml";
const RADIO: &str = "/etc/owly/radio.toml";

/// The ways owly borrows a card, as drivers.toml names them, with what each asks of Wi-Fi.
const MODES: [(&str, &str); 4] = [
    ("shared", "連著 Wi-Fi，共用路由器的頻道"),
    ("concurrent", "連著 Wi-Fi，另開頻道"),
    ("exclusive", "暫時斷開 Wi-Fi"),
    ("active-monitor", "暫時斷開 Wi-Fi（主動監聽）"),
];

/// What `owly doctor --json` says of the card AirDrop borrows, to name it and change its mode.
#[derive(Debug, Default, PartialEq)]
struct Card {
    name: String,
    driver: String,
    /// Its PCI or USB id, which its own entry in drivers.toml goes under.
    device: String,
    /// The modes the card can run, of `MODES`.
    modes: Vec<&'static str>,
}

fn read_card(report: &serde_json::Value) -> Option<Card> {
    let (station, driver, device) = (report["station"].as_str()?, report["driver"].as_str()?, report["device"].as_str()?);
    let can = |what: &str| report["card"][what].as_bool().unwrap_or(false);
    let modes = MODES
        .iter()
        .map(|(mode, _)| *mode)
        .filter(|mode| match *mode {
            "shared" => can("monitor_beside_station"),
            "concurrent" => can("go_beside_station"),
            "exclusive" => can("ibss") || can("ap"),
            _ => can("active_monitor"),
        })
        .collect();
    Some(Card { name: format!("{station}（{driver}）"), driver: driver.into(), device: device.into(), modes })
}

/// What the mode in use asks of Wi-Fi: not always the one chosen, as a card that runs beside
/// Wi-Fi takes its place while it is not connected.
fn need_text(report: &serde_json::Value) -> &'static str {
    match report["mode"].as_str() {
        Some("shared") => "借用時仍連著 Wi-Fi，路由器要在頻道 6、44 或 149",
        Some("concurrent") => "借用時仍連著 Wi-Fi，不限頻道",
        Some("exclusive" | "active-monitor") => "借用時會暫時斷開 Wi-Fi",
        _ => "",
    }
}

/// The card's entry in a drivers.toml: its own, else its driver's.
fn entry_of(table: &toml::Table, card: &Card) -> Option<toml::Table> {
    let of = |kind: &str, name: &str| table.get(kind)?.get(name)?.as_table().cloned();
    of("devices", &card.device).or_else(|| of("drivers", &card.driver))
}

/// owly's own entry for the card, the one for any other card where it has none.
fn packaged_entry(card: &Card) -> toml::Table {
    let table: toml::Table = PACKAGED_DRIVERS.parse().unwrap_or_default();
    entry_of(&table, card)
        .or_else(|| table.get("drivers")?.get("*")?.as_table().cloned())
        .unwrap_or_default()
}

/// The mode the card is set to, by `overrides` (/etc/owly/drivers.toml) or else by owly.
fn chosen_mode(overrides: &str, card: &Card) -> String {
    let mode = |entry: toml::Table| entry.get("mode").and_then(toml::Value::as_str).map(str::to_string);
    entry_of(&overrides.parse().unwrap_or_default(), card)
        .and_then(mode)
        .or_else(|| mode(packaged_entry(card)))
        .unwrap_or_default()
}

/// `overrides` with the card set to `mode`, the rest kept: owly's own mode takes the card's
/// entry out, and any other goes in as untested, with what else its entry said.
fn with_mode(overrides: &str, card: &Card, mode: &str) -> String {
    let mut table: toml::Table = overrides.parse().unwrap_or_default();
    let packaged = packaged_entry(card);
    let own = packaged.get("mode").and_then(toml::Value::as_str) == Some(mode);
    let mut entry = entry_of(&table, card).unwrap_or(packaged);
    let devices = table.entry("devices").or_insert_with(|| toml::Table::new().into());
    if let Some(devices) = devices.as_table_mut() {
        if own {
            devices.remove(&card.device);
        } else {
            entry.insert("mode".into(), mode.into());
            entry.insert("status".into(), "untested".into());
            // What was seen of the mode owly tested, not of this one.
            entry.remove("notes");
            devices.insert(card.device.clone(), entry.into());
        }
        if devices.is_empty() {
            table.remove("devices");
        }
    }
    toml::to_string(&table).unwrap_or_default()
}

/// The 網卡 group: the card with the way it is borrowed, and what is in the way of AirDrop.
#[derive(Clone)]
struct CardRows {
    group: adw::PreferencesGroup,
    mode: adw::ComboRow,
    blocked: adw::ActionRow,
    /// The card `mode` is showing, None while the row only shows what is.
    card: Rc<RefCell<Option<Card>>>,
}

/// Fills the 網卡 group from `owly doctor`, which asks owlyd, off the main loop.
fn show_card(rows: &CardRows) {
    let argv = ["owly", "doctor", "--json"].map(std::ffi::OsStr::new);
    let child = match gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE) {
        Ok(child) => child,
        Err(err) => {
            eprintln!("owly doctor: {err}");
            rows.group.set_visible(false);
            return;
        }
    };
    let rows = rows.clone();
    glib::spawn_future_local(async move {
        let report = match child.communicate_utf8_future(None).await {
            Ok((text, _)) => serde_json::from_str(text.as_deref().unwrap_or_default()).unwrap_or_default(),
            Err(err) => {
                eprintln!("owly doctor: {err}");
                serde_json::Value::Null
            }
        };
        rows.card.borrow_mut().take();
        let mut card = read_card(&report);
        rows.mode.set_visible(card.is_some());
        if let Some(card) = &mut card {
            let chosen = chosen_mode(&std::fs::read_to_string(DRIVERS).unwrap_or_default(), card);
            // A mode set by hand that the card says it cannot run is still the one chosen.
            if let Some((mode, _)) = MODES.iter().find(|(mode, _)| *mode == chosen && !card.modes.contains(mode)) {
                card.modes.push(mode);
            }
            card.modes.sort_by_key(|mode| MODES.iter().position(|(known, _)| known == mode));
            let labels: Vec<&str> =
                MODES.iter().filter(|(mode, _)| card.modes.contains(mode)).map(|(_, label)| *label).collect();
            rows.mode.set_title(&card.name);
            rows.mode.set_subtitle(need_text(&report));
            rows.mode.set_model(Some(&gtk::StringList::new(&labels)));
            rows.mode.set_selected(card.modes.iter().position(|mode| *mode == chosen).map_or(gtk::INVALID_LIST_POSITION, |at| at as u32));
        }
        *rows.card.borrow_mut() = card;
        let reason = report["missing"][0]["say"].as_str();
        rows.blocked.set_visible(reason.is_some());
        rows.blocked.set_subtitle(reason.unwrap_or_default());
        // Not is_visible(), which is false for every row of a group still hidden.
        rows.group.set_visible(rows.card.borrow().is_some() || reason.is_some());
    });
}

/// Sets the card to the mode chosen in `rows`, as root, and shows what came of it. A mode owly
/// has not tested on the card runs only once radio.toml allows it.
fn change_mode(rows: &CardRows) {
    let Some(card) = rows.card.borrow_mut().take() else { return };
    let Some(mode) = card.modes.get(rows.mode.selected() as usize) else { return };
    let drivers = with_mode(&std::fs::read_to_string(DRIVERS).unwrap_or_default(), &card, mode);
    let mut radio = std::fs::read_to_string(RADIO).unwrap_or_default();
    if chosen_mode(&drivers, &card) != chosen_mode("", &card) {
        radio = with_value(&radio, "allow_untested", toml::Value::Boolean(true));
    }
    let script = format!("mkdir -p /etc/owly && printf %s \"$1\" > {DRIVERS} && printf %s \"$2\" > {RADIO}");
    let rows = rows.clone();
    crate::as_root("更改 KoukeDrop 借用 Wi-Fi 網卡的方式", &["sh", "-c", &script, "sh", &drivers, &radio], None, move |_| {
        show_card(&rows)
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
    let card_rows = CardRows {
        group: card_group,
        mode: adw::ComboRow::new(),
        blocked: adw::ActionRow::builder().title("無法與 iPhone、iPad、Mac 互傳").build(),
        card: Rc::default(),
    };
    card_rows.group.add(&card_rows.mode);
    card_rows.group.add(&card_rows.blocked);
    page.add(&card_rows.group);
    card_rows.mode.connect_selected_notify(glib::clone!(
        #[strong]
        card_rows,
        move |_| change_mode(&card_rows)
    ));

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
    show_card(&card_rows);
    page.connect_map(move |_| show_card(&card_rows));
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
    fn the_card_changes_mode_in_an_entry_of_its_own() {
        let report = serde_json::json!({
            "station": "wlp9s0", "driver": "mt7925e", "device": "14c3:7925", "mode": "shared",
            "card": {"monitor_beside_station": true, "go_beside_station": true, "ap": true, "ibss": false, "active_monitor": false}
        });
        let card = read_card(&report).unwrap();
        assert_eq!(card.name, "wlp9s0（mt7925e）");
        assert_eq!(card.modes, ["shared", "concurrent", "exclusive"]);
        assert_eq!(need_text(&report), "借用時仍連著 Wi-Fi，路由器要在頻道 6、44 或 149");
        assert_eq!(read_card(&serde_json::Value::Null), None);
        // owly's own table says shared for this driver.
        assert_eq!(chosen_mode("", &card), "shared");

        let other = "[devices.\"8086:51f0\"]\nmode = \"exclusive\"\n";
        let changed = with_mode(other, &card, "exclusive");
        assert_eq!(chosen_mode(&changed, &card), "exclusive");
        let table: toml::Table = changed.parse().unwrap();
        let entry = table["devices"]["14c3:7925"].as_table().unwrap();
        assert_eq!(entry["status"].as_str(), Some("untested"));
        // What else owly's entry said comes along, as the card's entry replaces its driver's.
        assert_eq!(entry["mt76_pm_off"].as_bool(), Some(true));
        assert!(!entry.contains_key("notes"));
        assert!(table["devices"].get("8086:51f0").is_some());

        // A change keeps what the entry had, as channels set by hand.
        let kept = with_mode(&changed.replace("mt76_pm_off = true", "mt76_pm_off = true\nchannels = [149, 6]"), &card, "concurrent");
        assert!(kept.contains("channels = [149, 6]") && chosen_mode(&kept, &card) == "concurrent");
        // Back to owly's own, the entry goes, and the table with the last of them.
        assert_eq!(with_mode(&with_mode("", &card, "exclusive"), &card, "shared"), "");
    }
}
