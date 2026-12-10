//! The Appearance page, with the themes and GTK look it sets.

use super::*;

pub(crate) fn appearance_page(config: &Config, provider: &gtk::CssProvider) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let style = group("");
    let dark = output(
        "gsettings",
        &["get", "org.gnome.desktop.interface", "color-scheme"],
    )
    .is_some_and(|scheme| scheme.contains("dark"));
    let scheme = adw::ComboRow::builder()
        .title("配色")
        .model(&gtk::StringList::new(&["淺色", "深色"]))
        .selected(u32::from(dark))
        .build();
    scheme.connect_selected_notify(|row| {
        let value = if row.selected() == 1 {
            "prefer-dark"
        } else {
            "default"
        };
        run(
            "gsettings",
            &["set", "org.gnome.desktop.interface", "color-scheme", value],
        );
    });
    style.add(&scheme);

    let glass_look = provider.clone();
    style.add(&look_row(provider));
    let scroll_bars = adw::SwitchRow::builder()
        .title("一律顯示捲軸")
        .active(interface_setting("overlay-scrolling") == "false")
        .build();
    scroll_bars.connect_active_notify(|row| set_interface("overlay-scrolling", &(!row.is_active()).to_string()));
    style.add(&scroll_bars);
    page.add(&style);

    page.add(&window_buttons_group(config, provider.clone()));

    let themes = group("");
    themes.add(&theme_row(config, "圖示主題", "icon_theme", "icon-theme", false));
    themes.add(&converted_icons_row());
    themes.add(&own_icons_row());
    themes.add(&theme_row(config, "游標主題", "cursor_theme", "cursor-theme", true));
    page.add(&themes);

    let fonts = fonts_page(&glass_look);
    let bars = glass_group(config, "選單列與 Dock", ("bar", 0.5), |_| {});
    bars.add(&switch_row(config, "選單列背景", "menu_bar_background"));
    // GTK's menus and sidebars take their tint from the look, written again as it changes.
    let glass = glass_group(config, "選單、通知與視窗", ("glass", 0.8), move |opacity| {
        GLASS_OPACITY.set(opacity);
        if gtk_look_on() {
            if let Err(err) = set_gtk_look(true) {
                eprintln!("GTK look: {err}");
            }
            glass_look.load_from_string(&look_for(adw::StyleManager::default().is_dark()));
        }
    });
    let more = group("");
    more.add(&subpage_row("字型", || UI_FONT.with_borrow(Clone::clone), fonts));
    more.add(&subpage_row(
        "毛玻璃",
        || format!("不透明度 {:.0}%", GLASS_OPACITY.get() * 100.0),
        page_of_groups(&[bars, glass]),
    ));
    page.add(&more);
    page
}

/// The switch for Nekoland's look in GTK applications, which Settings takes at once through
/// `provider`.
fn look_row(provider: &gtk::CssProvider) -> adw::SwitchRow {
    let look = adw::SwitchRow::builder()
        .title("Nekoland 外觀")
        .subtitle("GTK app 重新開啟後套用")
        .active(gtk_look_on())
        .build();
    if gtk::minor_version() < GTK_LOOK_MINOR {
        look.set_sensitive(false);
        look.set_subtitle(&format!("需要 GTK 4.{GTK_LOOK_MINOR} 以上"));
    }
    let provider = provider.clone();
    let read_at_start = look_read_at_start();
    look.connect_active_notify(move |row| {
        let on = row.is_active();
        if let Err(err) = set_gtk_look(on) {
            eprintln!("GTK look: {err}");
            return;
        }
        set_gtk3_theme(on);
        if on {
            share_look_with_flatpaks();
            copy_gtk3_theme_to_snaps();
        } else {
            withdraw_kvantum_theme();
            withdraw_gtk3_theme_from_snaps();
        }
        let display = row.display();
        if on {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_USER,
            );
        } else {
            gtk::style_context_remove_provider_for_display(&display, &provider);
        }
        // What GTK read as Settings started cannot be taken back but by starting again.
        if !on && read_at_start {
            RESTART.set(Some("外觀"));
            if let Some(app) = row
                .root()
                .and_downcast::<gtk::Window>()
                .and_then(|window| window.application())
            {
                app.quit();
            }
        }
    });
    look
}

/// 視窗按鈕: their style, which the look in `button_look` takes at once, and their side.
fn window_buttons_group(config: &Config, button_look: gtk::CssProvider) -> adw::PreferencesGroup {
    let buttons = group("視窗按鈕");
    let button_style = adw::ComboRow::builder()
        .title("樣式")
        .model(&gtk::StringList::new(&["一般", "紅綠燈（柔和）", "紅綠燈（標準）"]))
        .selected(config.choice(&WINDOW_BUTTONS, "window_buttons"))
        .build();
    button_style.connect_selected_notify(move |row| {
        let Some(name) = WINDOW_BUTTONS.get(row.selected() as usize) else {
            return;
        };
        set(&format!("window_buttons = {name:?}"));
        WINDOW_BUTTON_STYLE.set(name);
        if gtk_look_on() {
            if let Err(err) = set_gtk_look(true) {
                eprintln!("GTK look: {err}");
            }
            button_look.load_from_string(&look_for(adw::StyleManager::default().is_dark()));
        }
    });
    buttons.add(&button_style);
    let at_start = buttons_at_start(&output("gsettings", &["get", WM_PREFERENCES, "button-layout"]).unwrap_or_default());
    let side = adw::ComboRow::builder()
        .title("位置")
        .model(&gtk::StringList::new(&["右側", "左側"]))
        .selected(u32::from(at_start))
        .build();
    side.connect_selected_notify(|row| {
        let layout = if row.selected() == 1 { BUTTONS_LEFT } else { BUTTONS_RIGHT };
        run("gsettings", &["set", WM_PREFERENCES, "button-layout", layout]);
    });
    buttons.add(&side);
    buttons
}

/// A row choosing a theme for Nekoland's `key` and GNOME's `gsetting` together; 預設 leaves
/// both to their own choice.
pub(crate) fn theme_row(config: &Config, title: &str, key: &'static str, gsetting: &'static str, cursors: bool) -> adw::ComboRow {
    let themes: Vec<String> = themes::installed(cursors).into_iter().map(|theme| theme.name).collect();
    let labels: Vec<&str> = std::iter::once("預設").chain(themes.iter().map(String::as_str)).collect();
    let current = config.word(key);
    let row = adw::ComboRow::builder()
        .title(title)
        .model(&gtk::StringList::new(&labels))
        .selected(themes.iter().position(|theme| theme == current).map_or(0, |at| at + 1) as u32)
        .build();
    row.connect_selected_notify(move |row| match row.selected().checked_sub(1) {
        None => {
            unset(key);
            run("gsettings", &["reset", INTERFACE, gsetting]);
        }
        Some(at) => {
            if let Some(theme) = themes.get(at as usize) {
                set(&format!("{key} = {}", toml_string(theme)));
                set_interface(gsetting, &format!("'{theme}'"));
            }
        }
    });
    row
}

/// The hand-drawn icons of Nekoland's own icon theme, as install.sh puts them.
pub(crate) const DRAWN_ICONS: &str = "/usr/local/share/icons/Nekoland/scalable/apps";
/// The SVG icons in `dir`, by name.
pub(crate) fn icons_in(dir: &Path) -> Vec<PathBuf> {
    let mut icons: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "svg"))
        .collect();
    icons.sort();
    icons
}

/// Whether other applications' icons are redrawn on Nekoland's tile; turning it on makes
/// them, off removes them, and either way the compositor looks its icons up again.
pub(crate) fn converted_icons_row() -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title("轉換其他應用程式的圖示")
        .active(!themes::converted_icons().is_empty())
        .build();
    row.connect_active_notify(|row| {
        let remove = !row.is_active();
        row.set_sensitive(false);
        let row = row.clone();
        glib::spawn_future_local(async move {
            // Several seconds for a few hundred icons, so not on the main loop.
            let _ = gio::spawn_blocking(move || {
                run("nekoland-conform-icons", if remove { &["--remove"] } else { &[] });
                run("nekoland", &["msg", "reload"]);
            })
            .await;
            row.set_sensitive(true);
        });
    });
    row
}

/// Opens the list of Nekoland's icons: which are drawn by hand, which are converted.
pub(crate) fn own_icons_row() -> adw::ActionRow {
    let row = adw::ActionRow::builder().title("Nekoland 圖示").activatable(true).build();
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    row.connect_activated(own_icons_dialog);
    row
}

pub(crate) fn own_icons_dialog(parent: &adw::ActionRow) {
    let page = adw::PreferencesPage::new();
    for (title, icons) in [
        ("手繪", icons_in(Path::new(DRAWN_ICONS))),
        ("自動演算", themes::converted_icons()),
    ] {
        let icons_group = adw::PreferencesGroup::builder()
            .title(title)
            .description(icons.len().to_string())
            .build();
        let flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .max_children_per_line(12)
            .min_children_per_line(6)
            .column_spacing(6)
            .row_spacing(6)
            .homogeneous(true)
            .build();
        icons_group.add(&flow);
        page.add(&icons_group);
        // A few at a time: each is an SVG with filters, and there may be hundreds.
        let mut icons = icons.into_iter();
        glib::idle_add_local(move || {
            for path in icons.by_ref().take(8) {
                let name = path.file_stem().map(|stem| stem.to_string_lossy().into_owned());
                let image = gtk::Image::builder().file(path.to_string_lossy()).pixel_size(48).build();
                image.set_tooltip_text(name.as_deref());
                flow.append(&image);
            }
            if icons.len() == 0 {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&page));
    adw::Dialog::builder()
        .title("Nekoland 圖示")
        .content_width(760)
        .content_height(640)
        .child(&view)
        .build()
        .present(Some(parent));
}

/// The opacity and blur of one kind of glass, Nekoland's `<key>_opacity` and `<key>_blur`;
/// `opacity_changed` is told each new opacity once Nekoland has it.
pub(crate) fn glass_group(
    config: &Config,
    title: &str,
    (key, opacity): (&'static str, f64),
    opacity_changed: impl Fn(f64) + 'static,
) -> adw::PreferencesGroup {
    let glass = group(title);
    glass.add(&scale_row(
        "不透明度",
        config.number(&format!("{key}_opacity"), opacity),
        (0.0, 1.0, 0.05),
        percent,
        move |opacity| {
            set(&format!("{key}_opacity = {opacity:.2}"));
            opacity_changed(opacity);
        },
    ));
    glass.add(&scale_row(
        "模糊程度",
        config.number(&format!("{key}_blur"), 0.5),
        (0.0, 1.0, 0.05),
        percent,
        move |blur| set(&format!("{key}_blur = {blur:.2}")),
    ));
    glass
}

/// Nekoland's design language for GTK 4 and libadwaita applications, as libadwaita's
/// variables; see the file for what it reaches.
pub(crate) const GTK_LOOK: &str = include_str!("../../../../data/themes/gtk/nekoland.css");
/// Where Nekoland's look goes, in a folder of its own beside GTK's user stylesheet.
pub(crate) const GTK_LOOK_FILE: &str = "nekoland/look.css";
/// What GTK's own user stylesheet imports it with, the rest of that file left as it is.
pub(crate) const GTK_IMPORT: &str = "@import url(\"nekoland/look.css\");";
/// The import of earlier versions, from beside that stylesheet; taken out for the one above.
pub(crate) const OLD_GTK_IMPORT: &str = "@import url(\"nekoland.css\");";
/// The first GTK whose stylesheets read the look's variables and its dark media query.
pub(crate) const GTK_LOOK_MINOR: u32 = 20;

/// Nekoland's `window_buttons`: the look's grey circles, or traffic lights in one of two
/// palettes.
pub(crate) const WINDOW_BUTTONS: [&str; 3] = ["plain", "soft", "standard"];
const BUTTON_RULES: &str = include_str!("../../../../data/themes/gtk/window-buttons.css");
const GTK3_BUTTON_RULES: &str = include_str!("../../../../data/themes/gtk3/window-buttons.css");
/// GNOME's `button-layout` with the buttons at the right, as install.sh makes the default,
/// and at the left in the Mac's order.
const BUTTONS_RIGHT: &str = "':minimize,maximize,close'";
const BUTTONS_LEFT: &str = "'close,minimize,maximize:'";

/// Whether a `button-layout` has the close button before the title.
pub(crate) fn buttons_at_start(layout: &str) -> bool {
    layout.trim().trim_matches('\'').split(':').next().is_some_and(|start| start.contains("close"))
}

/// The traffic lights' colours, as CSS variables light and dark, for a style that has them.
fn button_palette(style: &str) -> Option<&'static str> {
    match style {
        "soft" => Some(include_str!("../../../../data/themes/gtk/window-buttons-soft.css")),
        "standard" => Some(include_str!("../../../../data/themes/gtk/window-buttons-standard.css")),
        _ => None,
    }
}

/// The part of a stylesheet inside its dark media query, without the query.
fn dark_part(css: &str) -> &str {
    css.split_once("@media (prefers-color-scheme: dark) {")
        .and_then(|(_, part)| part.trim_end().strip_suffix('}'))
        .unwrap_or_default()
}

/// A colour a palette gives `--nekoland-<name>` outside its dark media query.
fn light_color<'a>(palette: &'a str, name: &str) -> Option<&'a str> {
    let light = palette.split("@media").next()?;
    let (_, rest) = light.split_once(&format!("--nekoland-{name}:"))?;
    Some(rest.split(';').next()?.trim())
}

/// The look as GTK's user stylesheet takes it, with Nekoland's glass opacity, font and
/// window buttons.
pub(crate) fn gtk_look() -> String {
    let opacity = GLASS_OPACITY.get() * 100.0;
    // As Nekoland's own glass keeps 60% of its tint in the dark (glass.rs DARK_SHARE).
    let dark = opacity * 0.6;
    let font = UI_FONT.with_borrow(|font| css_family(font));
    let buttons = button_palette(WINDOW_BUTTON_STYLE.get())
        .map(|palette| format!("{palette}{BUTTON_RULES}"))
        .unwrap_or_default();
    format!(
        "{GTK_LOOK}\n:root {{ --nekoland-glass-opacity: {opacity:.0}%; \
         --nekoland-glass-opacity-dark: {dark:.0}%; \
         --nekoland-font: {font}, \"Noto Sans CJK TC\", sans-serif; }}\n{buttons}"
    )
}

/// The traffic lights for GTK 3's user stylesheet, which has no variables: the palette's
/// light colours named as the rules take them.
// shortcut: GTK 3 programs get the light colours in the dark too; a dark copy would need its own file the dark theme imports.
pub(crate) fn gtk3_look() -> Option<String> {
    let palette = button_palette(WINDOW_BUTTON_STYLE.get())?;
    let mut css = String::new();
    for name in ["close", "minimize", "maximize"] {
        css += &format!("@define-color nekoland_{name} {};\n", light_color(palette, name)?);
    }
    Some(css + GTK3_BUTTON_RULES)
}

/// A family's name as CSS quotes it; quotes and backslashes in it are left out.
pub(crate) fn css_family(family: &str) -> String {
    format!("\"{}\"", family.replace(['"', '\\'], ""))
}

/// The look for a stylesheet Settings loads itself, which GTK reads light whatever the
/// system is: when dark, its dark colours are put in outside their media query.
pub(crate) fn look_for(dark: bool) -> String {
    if !dark {
        return gtk_look();
    }
    let buttons = button_palette(WINDOW_BUTTON_STYLE.get()).map(dark_part).unwrap_or_default();
    format!("{}{}{buttons}", gtk_look(), dark_part(GTK_LOOK))
}

/// Where GTK 4 reads the user's stylesheet, and where Nekoland's goes beside it.
pub(crate) fn gtk_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
        .join("gtk-4.0")
}

pub(crate) fn gtk_look_on() -> bool {
    std::fs::read_to_string(gtk_dir().join("gtk.css")).is_ok_and(|text| {
        text.lines().any(|line| [GTK_IMPORT, OLD_GTK_IMPORT].contains(&line.trim()))
    })
}

pub(crate) use crate::atomic_write::write_atomic;

/// Imports Nekoland's look into GTK's user stylesheet, or takes it out again, keeping
/// whatever else is there; GTK 3's has the look's window buttons, when they are not its own.
pub(crate) fn set_gtk_look(on: bool) -> std::io::Result<()> {
    set_user_stylesheet(&gtk_dir(), on.then(gtk_look))?;
    set_user_stylesheet(&gtk_dir().with_file_name("gtk-3.0"), gtk3_look().filter(|_| on))
}

/// Puts `look` in GTK's user stylesheet in `dir`, imported before its other rules, or takes
/// it out for `None`.
fn set_user_stylesheet(dir: &Path, look: Option<String>) -> std::io::Result<()> {
    let user = dir.join("gtk.css");
    let text = match std::fs::read_to_string(&user) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err),
    };
    let mut lines: Vec<&str> = text
        .lines()
        .filter(|line| ![GTK_IMPORT, OLD_GTK_IMPORT].contains(&line.trim()))
        .collect();
    let file = dir.join(GTK_LOOK_FILE);
    let on = look.is_some();
    if let Some(look) = look {
        std::fs::create_dir_all(file.parent().expect("a folder"))?;
        write_atomic(&file, &look)?;
        // An import counts only before any rule.
        lines.insert(0, GTK_IMPORT);
    } else if let Err(err) = std::fs::remove_file(&file) {
        if err.kind() != std::io::ErrorKind::NotFound {
            return Err(err);
        }
    }
    if lines.is_empty() && !on {
        return match std::fs::remove_file(&user) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        };
    }
    write_atomic(&user, &(lines.join("\n") + "\n"))
}

/// The GTK 3 theme of the look, which install.sh puts in /usr/local/share/themes, is
/// GNOME's `gtk-theme` while the look is on: GTK 3 programs read it on Wayland, and the
/// compositor gives it to X11 ones as XSettings. Off, it is put back to the default, unless
/// another was chosen.
pub(crate) fn set_gtk3_theme(on: bool) {
    let current = interface_setting("gtk-theme");
    if on {
        if current != GTK3_THEME {
            set_interface("gtk-theme", &format!("'{GTK3_THEME}'"));
        }
    } else if current == GTK3_THEME {
        run("gsettings", &["reset", INTERFACE, "gtk-theme"]);
    }
}

/// Flatpak applications read GTK 4's user stylesheet, and Kvantum's choice of theme for Qt,
/// from folders of their own: they are let read the person's, as the applications outside
/// read them, and given the look's Kvantum theme there, as /usr/share is not theirs. What
/// they are let read stays when the look is turned off, as there is no look in it then.
pub(crate) fn share_look_with_flatpaks() {
    if glib::find_program_in_path("flatpak").is_none() {
        return;
    }
    let overrides = std::fs::read_to_string(glib::user_data_dir().join("flatpak/overrides/global"));
    let overrides = overrides.unwrap_or_default();
    let granted = overrides.lines().find_map(|line| line.strip_prefix("filesystems=")).unwrap_or_default();
    let missing: Vec<String> = FLATPAK_FOLDERS
        .iter()
        .filter(|folder| !granted.split(';').any(|granted| granted == **folder))
        .map(|folder| format!("--filesystem={folder}"))
        .collect();
    if !missing.is_empty() {
        let mut args = vec!["override", "--user"];
        args.extend(missing.iter().map(String::as_str));
        run("flatpak", &args);
    }
    if let Err(err) = share_menus_with_flatpaks(&overrides) {
        eprintln!("menus library for Flatpak: {err}");
    }
    if let Err(err) = copy_kvantum_theme() {
        eprintln!("Kvantum theme: {err}");
    }
    std::thread::spawn(install_kvantum_styles);
}

const FLATPAK_FOLDERS: [&str; 3] = ["xdg-config/gtk-4.0:ro", "xdg-config/Kvantum:ro", "xdg-data/nekoland/flatpak:ro"];
/// The library the compositor preloads into what it starts (crates/menus/src/lib.rs), beside the
/// programs, and the folder in the person's data that Flatpak applications are let read.
const MENUS_LIBRARY: &str = "libnekoland_menus.so";
const FLATPAK_MENUS_DIR: &str = "nekoland/flatpak";

/// GTK's popovers without an arrow and its rows of toggles a group, in Flatpak applications
/// too: the sandbox starts them without the compositor's LD_PRELOAD and cannot see /usr/local,
/// so a copy of the library is kept where they may read it and preloaded there, through
/// Flatpak's own overrides. It needs no newer C library than 2.34, which runtimes have.
fn share_menus_with_flatpaks(overrides: &str) -> std::io::Result<()> {
    let Ok(bytes) = std::fs::read(std::env::current_exe()?.with_file_name(MENUS_LIBRARY)) else {
        // Not installed beside Settings: nothing to share.
        return Ok(());
    };
    let copy = glib::user_data_dir().join(FLATPAK_MENUS_DIR).join(MENUS_LIBRARY);
    if std::fs::read(&copy).ok().as_deref() != Some(bytes.as_slice()) {
        // Renamed into place, as a running application has the old one mapped.
        write_atomic(&copy, &bytes)?;
    }
    let preloaded = overrides.lines().find_map(|line| line.strip_prefix("LD_PRELOAD=")).unwrap_or_default();
    if let Some(preload) = preload_with(preloaded, &copy.to_string_lossy()) {
        run("flatpak", &["override", "--user", &format!("--env=LD_PRELOAD={preload}")]);
    }
    Ok(())
}

/// What LD_PRELOAD becomes with `library` first in it, or nothing if it is there already;
/// what someone else preloads is kept.
fn preload_with(preloaded: &str, library: &str) -> Option<String> {
    if preloaded.split([' ', ':']).any(|one| one == library) {
        return None;
    }
    Some(if preloaded.is_empty() { library.to_owned() } else { format!("{library} {preloaded}") })
}
/// Where install.sh puts the look's Kvantum theme, for Qt programs outside Flatpak.
const KVANTUM_THEME: &str = "/usr/share/Kvantum/Nekoland";

fn kvantum_theme_copy() -> std::path::PathBuf {
    glib::user_config_dir().join("Kvantum/Nekoland")
}

/// Copies the look's Kvantum theme to the person's Kvantum folder, which Flatpak's Qt
/// applications can read, when it is not there as it is.
fn copy_kvantum_theme() -> std::io::Result<()> {
    let theme = std::path::Path::new(KVANTUM_THEME);
    // Not installed: Qt applications keep their own style.
    if !theme.is_dir() {
        return Ok(());
    }
    copy_folder(theme, &kvantum_theme_copy())
}

/// Copies `from` and what is in it to `to`, leaving alone the files already the same.
fn copy_folder(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    let files = std::fs::read_dir(from)?;
    std::fs::create_dir_all(to)?;
    for file in files {
        let file = file?;
        let copy = to.join(file.file_name());
        if file.file_type()?.is_dir() {
            copy_folder(&file.path(), &copy)?;
            continue;
        }
        let text = std::fs::read(file.path())?;
        if std::fs::read(&copy).ok().as_ref() != Some(&text) {
            std::fs::write(&copy, text)?;
        }
    }
    Ok(())
}

/// Where install.sh puts the look's GTK 3 theme.
const GTK3_THEME_DIR: &str = "/usr/local/share/themes/Nekoland";

/// The copy of the GTK 3 theme in each snap's own data folder, one of those GTK in the snap
/// looks for themes in: a snap sees neither /usr/local nor the person's own folders, and
/// draws in Adwaita without it. Its ~/.themes is a link the snap makes to its own themes.
fn snap_theme_copies() -> Vec<std::path::PathBuf> {
    let Ok(snaps) = std::fs::read_dir(glib::home_dir().join("snap")) else {
        return Vec::new();
    };
    snaps
        .filter_map(Result::ok)
        .map(|snap| snap.path().join("current"))
        .filter(|home| home.is_dir())
        .map(|home| home.join("themes").join(GTK3_THEME))
        .collect()
}

/// Gives each snap the look's GTK 3 theme, as the programs outside have it.
pub(crate) fn copy_gtk3_theme_to_snaps() {
    if !std::path::Path::new(GTK3_THEME_DIR).is_dir() {
        return;
    }
    for copy in snap_theme_copies() {
        if let Err(err) = copy_folder(std::path::Path::new(GTK3_THEME_DIR), &copy) {
            eprintln!("GTK 3 theme for {}: {err}", copy.display());
        }
    }
}

/// Takes the snaps' copies of the GTK 3 theme back, with the look.
pub(crate) fn withdraw_gtk3_theme_from_snaps() {
    for copy in snap_theme_copies() {
        match std::fs::remove_dir_all(&copy) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                eprintln!("GTK 3 theme for {}: {err}", copy.display())
            }
            _ => {}
        }
    }
}

/// Takes the copy of the look's Kvantum theme back, with the look.
pub(crate) fn withdraw_kvantum_theme() {
    match std::fs::remove_dir_all(kvantum_theme_copy()) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => eprintln!("Kvantum theme: {err}"),
        _ => {}
    }
}

/// Installs Kvantum's style for each KDE runtime Flatpak applications run on, from Flathub,
/// which has it for some versions only; on the rest they keep their own style.
fn install_kvantum_styles() {
    let Some(runtimes) = output("flatpak", &["list", "--runtime", "--columns=application,branch"]) else {
        return;
    };
    let installed: Vec<(&str, &str)> = runtimes.lines().filter_map(|line| line.split_once('\t')).collect();
    let user_flathub = output("flatpak", &["remotes", "--user", "--columns=name"])
        .is_some_and(|remotes| remotes.lines().any(|remote| remote.trim() == "flathub"));
    let installation = if user_flathub { "--user" } else { "--system" };
    for (_, branch) in installed.iter().filter(|(runtime, _)| *runtime == "org.kde.Platform") {
        if installed.contains(&(KVANTUM_STYLE, branch)) {
            continue;
        }
        let style = format!("{KVANTUM_STYLE}//{branch}");
        let args = ["install", installation, "--noninteractive", "-y", "flathub", &style];
        match Command::new("flatpak").args(args).output() {
            Ok(done) if done.status.success() => {}
            Ok(done) => eprintln!("{style}: {}", String::from_utf8_lossy(&done.stderr).trim()),
            Err(err) => eprintln!("flatpak: {err}"),
        }
    }
}

const KVANTUM_STYLE: &str = "org.kde.KStyle.Kvantum";

pub(crate) const GTK3_THEME: &str = "Nekoland";

#[cfg(test)]
mod tests {
    #[test]
    fn the_library_is_preloaded_once_and_others_are_kept() {
        let ours = "/home/a/.local/share/nekoland/flatpak/libnekoland_menus.so";
        assert_eq!(super::preload_with("", ours).as_deref(), Some(ours));
        assert_eq!(super::preload_with("/x/libother.so", ours), Some(format!("{ours} /x/libother.so")));
        assert_eq!(super::preload_with(&format!("/x/libother.so:{ours}"), ours), None);
        assert_eq!(super::preload_with(ours, ours), None);
    }

    #[test]
    fn a_theme_is_copied_with_its_subfolders() {
        let dir = std::env::temp_dir().join(format!("nekoland-appearance-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (from, to) = (dir.join("Nekoland"), dir.join("snap/themes/Nekoland"));
        std::fs::create_dir_all(from.join("gtk-3.0")).unwrap();
        std::fs::write(from.join("index.theme"), "[Desktop Entry]").unwrap();
        std::fs::write(from.join("gtk-3.0/gtk.css"), "window {}").unwrap();

        super::copy_folder(&from, &to).unwrap();
        assert_eq!(std::fs::read_to_string(to.join("index.theme")).unwrap(), "[Desktop Entry]");
        assert_eq!(std::fs::read_to_string(to.join("gtk-3.0/gtk.css")).unwrap(), "window {}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
