//! Settings' 鍵盤快速鍵 page: every action's keys, each of which can be given others, taken
//! away or put back, as the shortcuts crate keeps them; and the shortcuts programs asked for
//! through the GlobalShortcuts portal and were allowed, by program, whose keys can be changed
//! the same way and which can be taken back.

use std::{cell::RefCell, rc::Rc};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use shortcuts::{Action, AppKeys, Combo, Custom, Grants};

use crate::{alert, group, set, unset, Config};

/// What a row gives keys to: one of Nekoland's actions, or a shortcut a program was allowed,
/// by the program's application ID and its own ID for it.
#[derive(Clone, PartialEq)]
enum Target {
    Action(&'static Action),
    Granted(String, String),
}

/// The configuration's own keys, and the programs' shortcuts, as this page last wrote them.
struct Shortcuts {
    custom: Custom,
    grants: Grants,
    /// What was last written of each, for a change to write only what it changed: each
    /// setting written has the compositor read the configuration again.
    written: (Custom, Grants),
}

impl Shortcuts {
    fn read(config: &Config) -> Self {
        let value = |key: &str| config.get(key).cloned();
        let custom: Custom = value("shortcuts")
            .and_then(|value| value.try_into().inspect_err(|err| eprintln!("shortcuts: {err}")).ok())
            .unwrap_or_default();
        let grants: Grants = value("global_shortcuts")
            .and_then(|value| value.try_into().inspect_err(|err| eprintln!("global_shortcuts: {err}")).ok())
            .unwrap_or_default();
        Self {
            written: (custom.clone(), grants.clone()),
            custom,
            grants,
        }
    }

    /// Gives `target` these keys; None puts an action's own back, and takes a program's away.
    fn give(&mut self, target: &Target, keys: Option<Vec<Combo>>) {
        match (target, keys) {
            (Target::Action(action), Some(keys)) => {
                self.custom.insert(action.id.to_string(), keys.iter().map(Combo::to_string).collect());
            }
            (Target::Action(action), None) => {
                self.custom.remove(action.id);
            }
            (Target::Granted(app, id), keys) => {
                if let Some(granted) = self.grants.get_mut(app).and_then(|shortcuts| shortcuts.get_mut(id)) {
                    granted.keys = keys.unwrap_or_default().iter().map(Combo::to_string).collect();
                }
            }
        }
    }

    fn write(&mut self) {
        if self.custom != self.written.0 {
            write_setting("shortcuts", &self.custom, self.custom.is_empty());
        }
        if self.grants != self.written.1 {
            write_setting("global_shortcuts", &self.grants, self.grants.is_empty());
        }
        self.written = (self.custom.clone(), self.grants.clone());
    }

    fn keys(&self, target: &Target) -> Vec<Combo> {
        match target {
            Target::Action(action) => shortcuts::keys(&self.custom, action.id),
            Target::Granted(app, id) => {
                self.grants.get(app).and_then(|shortcuts| shortcuts.get(id)).map(shortcuts::Granted::combos).unwrap_or_default()
            }
        }
    }

    /// What other than `target` has `combo` now.
    fn holder(&self, combo: &Combo, target: &Target) -> Option<Target> {
        let action = shortcuts::bindings(&self.custom)
            .into_iter()
            .find(|(action, keys)| Target::Action(action) != *target && keys.contains(combo))
            .map(|(action, _)| Target::Action(action));
        action.or_else(|| {
            let except = match target {
                Target::Granted(app, id) => Some((app.as_str(), id.as_str())),
                Target::Action(_) => None,
            };
            shortcuts::granted_holder(&self.grants, combo, except).map(|(app, id)| Target::Granted(app.into(), id.into()))
        })
    }

    /// How `target` is named in a question about it.
    fn title(&self, target: &Target) -> String {
        match target {
            Target::Action(action) => action.title.to_string(),
            Target::Granted(app, id) => {
                let description = self.grants.get(app).and_then(|shortcuts| shortcuts.get(id)).map(|granted| granted.description.as_str());
                format!("{}：{}", app_name(app), description.unwrap_or(id))
            }
        }
    }
}

/// Writes `key` as `value`, or takes it out for an `empty` one.
fn write_setting(key: &str, value: &impl serde::Serialize, empty: bool) {
    if empty {
        unset(key);
        return;
    }
    match toml::Value::try_from(value) {
        Ok(value) => set(&format!("{key} = {value}")),
        Err(err) => eprintln!("{key}: {err}"),
    }
}

/// A program's name, from its desktop entry, else its application ID.
fn app_name(app_id: &str) -> String {
    gio::DesktopAppInfo::new(&format!("{app_id}.desktop")).map_or_else(|| app_id.to_string(), |app| app.name().to_string())
}

/// What a row shows for its keys, the names of each combination's: an application action
/// without keys of its own still has the keys applications take by themselves.
fn key_names(shortcuts: &Shortcuts, target: &Target) -> Vec<Vec<String>> {
    let keys = shortcuts.keys(target);
    if keys.is_empty() {
        let Target::Action(action) = target else {
            return Vec::new();
        };
        let native = shortcuts::native(action, "", &AppKeys::new());
        return match native.as_slice() {
            [only] => vec![only.key_names()],
            _ => Vec::new(),
        };
    }
    keys.iter().map(Combo::key_names).collect()
}

/// Puts each key in a tip of its own, as the design language draws one, a combination to a
/// line, or says there is none.
fn show_keys(keys: &gtk::Box, combos: &[Vec<String>]) {
    while let Some(shown) = keys.first_child() {
        keys.remove(&shown);
    }
    if combos.is_empty() {
        keys.append(&gtk::Label::builder().label("未設定").css_classes(["dim-label"]).halign(gtk::Align::End).build());
    }
    for names in combos {
        let combo = gtk::Box::builder().spacing(4).halign(gtk::Align::End).build();
        for (index, name) in names.iter().enumerate() {
            if index > 0 {
                combo.append(&gtk::Label::builder().label("+").css_classes(["dim-label"]).build());
            }
            combo.append(&gtk::Label::builder().label(name).css_classes(["nk-tip"]).build());
        }
        keys.append(&combo);
    }
}

/// A row for `target`, its keys and the button that puts its own back.
type Row = (Target, adw::ActionRow, gtk::Box, gtk::Button);

fn row(title: &str, target: Target) -> Row {
    let row = adw::ActionRow::builder().title(title).activatable(true).build();
    // One a line: several side by side would squeeze the title into a column.
    let keys = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .margin_top(8)
        .margin_bottom(8)
        .valign(gtk::Align::Center)
        .build();
    let reset = gtk::Button::builder()
        .icon_name("edit-undo-symbolic")
        .tooltip_text("還原預設值")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    row.add_suffix(&keys);
    row.add_suffix(&reset);
    (target, row, keys, reset)
}

pub fn shortcuts_page(config: &Config) -> adw::PreferencesPage {
    let state = Rc::new(RefCell::new(Shortcuts::read(config)));
    let page = adw::PreferencesPage::new();

    let mut rows = Vec::new();
    for shown in shortcuts::Group::ALL {
        let listed = group(shown.title());
        for action in shortcuts::actions().iter().filter(|action| action.group == shown) {
            let made = row(action.title, Target::Action(action));
            listed.add(&made.1);
            rows.push(made);
        }
        page.add(&listed);
    }
    let programs = programs_groups(&page, &state, &mut rows);

    let restore = group("");
    let restore_row = adw::ActionRow::builder()
        .title("還原所有快速鍵")
        .activatable(true)
        .css_classes(["error"])
        .build();
    restore.add(&restore_row);
    page.add(&restore);

    let rows = Rc::new(rows);
    let shown: Vec<(String, adw::PreferencesGroup)> = programs.iter().map(|(app, group, _)| (app.clone(), group.clone())).collect();
    let refresh: Rc<dyn Fn()> = Rc::new(glib::clone!(
        #[strong]
        state,
        #[strong]
        rows,
        #[weak]
        restore,
        move || {
            let shortcuts = state.borrow();
            for (target, _, keys, reset) in rows.iter() {
                show_keys(keys, &key_names(&shortcuts, target));
                let custom = matches!(target, Target::Action(action) if shortcuts::is_custom(&shortcuts.custom, action.id));
                reset.set_visible(custom);
            }
            for (app, group) in &shown {
                group.set_visible(shortcuts.grants.contains_key(app));
            }
            restore.set_visible(!shortcuts.custom.is_empty());
        }
    ));
    refresh();

    for (target, row, _, reset) in rows.iter() {
        row.connect_activated(glib::clone!(
            #[strong]
            state,
            #[strong]
            refresh,
            #[strong]
            target,
            move |row| record(row, &target, &state, &refresh)
        ));
        reset.connect_clicked(glib::clone!(
            #[strong]
            state,
            #[strong]
            refresh,
            #[strong]
            target,
            move |_| {
                let mut shortcuts = state.borrow_mut();
                shortcuts.give(&target, None);
                shortcuts.write();
                drop(shortcuts);
                refresh();
            }
        ));
    }
    for (app, _, remove) in programs {
        remove.connect_clicked(glib::clone!(
            #[strong]
            state,
            #[strong]
            refresh,
            move |button| revoke(button, &app, &state, &refresh)
        ));
    }
    restore_row.connect_activated(move |row| restore_all(row, &state, &refresh));

    page
}

/// A group for each program that was allowed shortcuts, with a row for each and a button
/// that takes them all back: the groups and their buttons, by application ID.
fn programs_groups(
    page: &adw::PreferencesPage,
    state: &Rc<RefCell<Shortcuts>>,
    rows: &mut Vec<Row>,
) -> Vec<(String, adw::PreferencesGroup, gtk::Button)> {
    let shortcuts = state.borrow();
    let mut groups = Vec::new();
    for (app, granted) in &shortcuts.grants {
        let listed = group(&app_name(app));
        listed.set_description(Some("App 要求的全域快速鍵，在任何視窗中都能使用"));
        let remove = gtk::Button::builder()
            .css_classes(["flat", "destructive-action"])
            .label("移除")
            .valign(gtk::Align::Center)
            .build();
        listed.set_header_suffix(Some(&remove));
        for (id, granted) in granted {
            let title = if granted.description.is_empty() { id } else { &granted.description };
            let made = row(title, Target::Granted(app.clone(), id.clone()));
            listed.add(&made.1);
            rows.push(made);
        }
        page.add(&listed);
        groups.push((app.clone(), listed, remove));
    }
    groups
}

/// Asks before taking back every shortcut the program `app` was allowed, and takes them: it
/// asks again for them the next time it starts.
fn revoke(button: &gtk::Button, app: &str, state: &Rc<RefCell<Shortcuts>>, refresh: &Rc<dyn Fn()>) {
    let title = format!("要移除「{}」的全域快速鍵嗎？", app_name(app));
    let app = app.to_string();
    let (state, refresh) = (state.clone(), refresh.clone());
    alert::confirm(button, &title, Some("它下次要求時會再詢問你。"), "移除", move || {
        let mut shortcuts = state.borrow_mut();
        shortcuts.grants.remove(&app);
        shortcuts.write();
        drop(shortcuts);
        refresh();
    });
}

/// Asks before taking every custom shortcut away, and takes them.
fn restore_all(row: &adw::ActionRow, state: &Rc<RefCell<Shortcuts>>, refresh: &Rc<dyn Fn()>) {
    let alert = adw::AlertDialog::new(Some("還原所有快速鍵？"), Some("自訂的快速鍵會全部移除。"));
    alert.add_responses(&[("cancel", "取消"), ("restore", "還原")]);
    alert.set_response_appearance("restore", adw::ResponseAppearance::Destructive);
    alert.set_close_response("cancel");
    alert.connect_response(
        Some("restore"),
        glib::clone!(
            #[strong]
            state,
            #[strong]
            refresh,
            move |_, _| {
                let mut shortcuts = state.borrow_mut();
                shortcuts.custom.clear();
                shortcuts.write();
                drop(shortcuts);
                refresh();
            }
        ),
    );
    alert.present(Some(row));
}

/// Whether a key is a modifier, which a combination is made with rather than of.
fn is_modifier(key: gdk::Key) -> bool {
    key.name().is_some_and(|name| {
        [
            "Shift_",
            "Control_",
            "Alt_",
            "Super_",
            "Meta_",
            "Hyper_",
            "ISO_Level",
        ]
        .iter()
        .any(|start| name.starts_with(start))
    })
}

/// Takes the keys pressed next for `target`, in a dialog that has every key, Nekoland's
/// shortcuts too, while it is open.
fn record(row: &adw::ActionRow, target: &Target, state: &Rc<RefCell<Shortcuts>>, refresh: &Rc<dyn Fn()>) {
    let (title, custom, bound) = {
        let shortcuts = state.borrow();
        let custom = matches!(target, Target::Action(action) if shortcuts::is_custom(&shortcuts.custom, action.id));
        (shortcuts.title(target), custom, !shortcuts.keys(target).is_empty())
    };
    let alert = adw::AlertDialog::new(Some(&title), Some("按下新的組合鍵"));
    alert.add_response("cancel", "取消");
    alert.set_close_response("cancel");
    if bound {
        alert.add_response("clear", "清除");
    }
    if custom {
        alert.add_response("default", "還原預設值");
    }

    // The keys taken, while they wait for 取代 because something else has them.
    let pending: Rc<RefCell<Option<(Combo, Target)>>> = Rc::default();
    let apply = glib::clone!(
        #[strong]
        state,
        #[strong]
        refresh,
        #[strong]
        target,
        move |combo: Combo, holder: Option<Target>| {
            let mut shortcuts = state.borrow_mut();
            if let Some(holder) = holder {
                let rest: Vec<Combo> = shortcuts.keys(&holder).into_iter().filter(|keys| *keys != combo).collect();
                shortcuts.give(&holder, Some(rest));
            }
            shortcuts.give(&target, Some(vec![combo]));
            shortcuts.write();
            drop(shortcuts);
            refresh();
        }
    );
    let apply: Rc<dyn Fn(Combo, Option<Target>)> = Rc::new(apply);

    let taken = glib::clone!(
        #[weak]
        alert,
        #[strong]
        state,
        #[strong]
        pending,
        #[strong]
        apply,
        #[strong]
        target,
        move |combo: Combo| {
            // Super alone is Nekoland's own to give, as it is pressed and let go.
            let alone = combo.key == shortcuts::SUPER_ALONE && matches!(target, Target::Action(_));
            if !(combo.may_be_shortcut() || alone) {
                alert.set_body("需搭配 Ctrl、Alt 或 Super");
                return;
            }
            let holder = state.borrow().holder(&combo, &target);
            match holder {
                None => {
                    apply(combo, None);
                    alert.close();
                }
                Some(holder) => {
                    alert.set_body(&format!("{} 已用於「{}」", combo.label(), state.borrow().title(&holder)));
                    if !alert.has_response("replace") {
                        alert.add_response("replace", "取代");
                        alert.set_response_appearance("replace", adw::ResponseAppearance::Suggested);
                    }
                    *pending.borrow_mut() = Some((combo, holder));
                }
            }
        }
    );
    let taken: Rc<dyn Fn(Combo)> = Rc::new(taken);
    alert.add_controller(key_controller(&taken));
    connect_answer(&alert, target, (state, refresh), &pending, &apply);
    inhibit_shortcuts_while_open(row, &alert);
    alert.present(Some(row));
}

/// Takes what is pressed as keys for `taken`, Super alone too.
fn key_controller(taken: &Rc<dyn Fn(Combo)>) -> gtk::EventControllerKey {
    // Super pressed and let go with nothing between is a shortcut of its own.
    let super_alone = Rc::new(std::cell::Cell::new(false));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[strong]
        taken,
        #[strong]
        super_alone,
        move |_, key, code, modifiers| {
            super_alone.set(matches!(key, gdk::Key::Super_L | gdk::Key::Super_R));
            if is_modifier(key) {
                return glib::Propagation::Stop;
            }
            // The dialog's own Escape cancels it, whatever modifiers seem held.
            if key == gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            // The key as it is with no modifier, so that Shift with 3 is 3.
            let plain = gdk::Display::default()
                .and_then(|display| display.map_keycode(code))
                .and_then(|keys| keys.into_iter().find(|(at, _)| at.group() == 0 && at.level() == 0))
                .map(|(_, key)| key)
                .unwrap_or(key);
            let Some(name) = plain.name() else {
                return glib::Propagation::Stop;
            };
            taken(Combo {
                ctrl: modifiers.contains(gdk::ModifierType::CONTROL_MASK),
                alt: modifiers.contains(gdk::ModifierType::ALT_MASK),
                shift: modifiers.contains(gdk::ModifierType::SHIFT_MASK),
                logo: modifiers.contains(gdk::ModifierType::SUPER_MASK),
                key: name.to_string(),
            });
            glib::Propagation::Stop
        }
    ));
    keys.connect_key_released(glib::clone!(
        #[strong]
        taken,
        #[strong]
        super_alone,
        move |_, key, _, _| {
            if super_alone.take() && matches!(key, gdk::Key::Super_L | gdk::Key::Super_R) {
                taken(Combo::parse(shortcuts::SUPER_ALONE).expect("Super alone is a combination"));
            }
        }
    ));
    keys
}

/// Does what `alert` is answered with: takes the keys waiting in `pending` from what has
/// them, or clears `target`'s keys or puts its default back.
fn connect_answer(
    alert: &adw::AlertDialog,
    target: &Target,
    (state, refresh): (&Rc<RefCell<Shortcuts>>, &Rc<dyn Fn()>),
    pending: &Rc<RefCell<Option<(Combo, Target)>>>,
    apply: &Rc<dyn Fn(Combo, Option<Target>)>,
) {
    alert.connect_response(
        None,
        glib::clone!(
            #[strong]
            state,
            #[strong]
            refresh,
            #[strong]
            pending,
            #[strong]
            apply,
            #[strong]
            target,
            move |_, response| match response {
                "replace" => {
                    if let Some((combo, holder)) = pending.take() {
                        apply(combo, Some(holder));
                    }
                }
                "clear" | "default" => {
                    let mut shortcuts = state.borrow_mut();
                    shortcuts.give(&target, (response == "clear").then(Vec::new));
                    shortcuts.write();
                    drop(shortcuts);
                    refresh();
                }
                _ => {}
            }
        ),
    );
}

/// Nekoland's own shortcuts go to the dialog while it is open, as a key of theirs is what it
/// may be given.
fn inhibit_shortcuts_while_open(row: &adw::ActionRow, alert: &adw::AlertDialog) {
    let toplevel = row
        .root()
        .and_then(|root| root.surface())
        .and_downcast::<gdk::Toplevel>();
    if let Some(toplevel) = &toplevel {
        toplevel.inhibit_system_shortcuts(None::<&gdk::Event>);
    }
    alert.connect_closed(move |_| {
        if let Some(toplevel) = &toplevel {
            toplevel.restore_system_shortcuts();
        }
    });
}
