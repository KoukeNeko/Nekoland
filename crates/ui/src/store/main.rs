//! `nekoland-store`: Market. One list for software from every place it comes from
//! (Flathub, the Snap Store, Ubuntu's archive and other apt repositories, Homebrew), each
//! program once however many places have it, and on its page the places side by side to
//! install it from; icon and cursor themes from Pling, tried on before they are applied; and
//! `.deb` package files it is given to open.

use nekoland_ui::alert;
mod browsers;
mod choice;
mod deb;
use nekoland_ui::focus;
use common::ipc;
mod pling;
use nekoland_ui::program;
use nekoland_ui::removal;
use nekoland_ui::selfupdate;
use nekoland_ui::store::sources;
use nekoland_ui::split;
// Where the Dock finds an app's icon.
use nekoland_ui::launcher::apps;
use common::radius;
use nekoland_ui::themes;
use nekoland_ui::web;

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use pling::{Look, Theme};
use sources::{App, Kind, Offer, Repository, STANDARD};

const APP_ID: &str = "io.github.koukeneko.Nekoland.Store";
/// Opens on a page other than Explore: browsers, installed, updates, icons, cursors, a sidebar row's index,
/// search:WORDS, or app:WORDS for the first found app's page; for screenshots, as NEKOLAND_SETTINGS_PAGE is for Settings.
const PAGE_ENV: &str = "NEKOLAND_STORE_PAGE";

/// The option, and the action, that remove an app by its desktop file's ID.
const REMOVE_OPTION: &str = "remove";

/// The categories Explore shows, as freedesktop names them, with programs known to be
/// wanted put first.
const CATEGORIES: [(&str, &str, &[&str]); 7] = [
    (
        "繪圖與相片",
        "Graphics",
        &[
            "org.gimp.GIMP",
            "org.kde.krita",
            "org.inkscape.Inkscape",
            "org.darktable.Darktable",
            "org.blender.Blender",
            "com.github.PintaProject.Pinta",
        ],
    ),
    (
        "開發",
        "Development",
        &[
            "com.visualstudio.code",
            "org.gnome.Builder",
            "io.podman_desktop.PodmanDesktop",
            "com.jetbrains.IntelliJ-IDEA-Community",
        ],
    ),
    (
        "影音",
        "AudioVideo",
        &[
            "org.videolan.VLC",
            "org.kde.kdenlive",
            "com.obsproject.Studio",
            "org.audacityteam.Audacity",
            "com.spotify.Client",
        ],
    ),
    (
        "辦公",
        "Office",
        &[
            "org.libreoffice.LibreOffice",
            "md.obsidian.Obsidian",
            "org.onlyoffice.desktopeditors",
            "org.gnome.Evince",
        ],
    ),
    (
        "網路",
        "Network",
        &[
            "org.mozilla.firefox",
            "org.telegram.desktop",
            "org.signal.Signal",
            "com.discordapp.Discord",
            "org.mozilla.Thunderbird",
        ],
    ),
    (
        "遊戲",
        "Game",
        &[
            "com.valvesoftware.Steam",
            "net.lutris.Lutris",
            "com.heroicgameslauncher.hgl",
            "org.prismlauncher.PrismLauncher",
        ],
    ),
    (
        "工具",
        "Utility",
        &[
            "com.usebottles.bottles",
            "com.github.tchx84.Flatseal",
            "io.missioncenter.MissionCenter",
            "org.gnome.Calculator",
        ],
    ),
];

const CSS: &str = "
.store-tile { border-radius: 22%; background: var(--nekoland-fill, alpha(currentColor, .08)); }
.store-tile label { font-weight: 600; color: alpha(currentColor, .7); }
.store-name { font-size: 30px; font-weight: 700; }
.store-mono { font-family: monospace; }
.store-head-row { min-height: 30px; }
.store-head-row label { font-size: 12px; opacity: .7; }
row.store-source { min-height: 44px; }
row.store-source.picked { background: alpha(currentColor, .08); }
.store-muted { opacity: .55; }
.store-chip { font-size: 11px; padding: 1px 7px; border: 1px solid alpha(currentColor, .15); }
.store-chip.installed { background: var(--nekoland-ink, @accent_bg_color); color: var(--nekoland-on-ink, @accent_fg_color); border-color: transparent; }
.store-command { font-family: monospace; font-size: 15px; }
.store-fact-label { font-size: 12px; opacity: .7; }
.store-section { font-weight: 600; }
.store-card, .store-theme { padding: 0; }
flowbox.store-grid > flowboxchild { padding: 0; }
.store-get { font-size: 13px; font-weight: 600; padding: 4px 14px; border-radius: 999px; background: alpha(currentColor, .08); }
.store-get.installed { font-weight: 500; background: none; opacity: .6; }
.store-strip { min-height: 44px; padding: 0 8px 0 16px; background: alpha(currentColor, .05); }
.store-feature { padding: 22px 24px; background: @window_fg_color; color: @window_bg_color; }
.store-feature-kicker { font-size: 11px; opacity: .6; letter-spacing: .06em; }
.store-feature-title { font-size: 26px; font-weight: 700; }
.store-feature-line { opacity: .72; }
.store-feature .store-get { background: @window_bg_color; color: @window_fg_color; }
.store-facts { border-top: 1px solid alpha(currentColor, .1); border-bottom: 1px solid alpha(currentColor, .1); }
.store-facts > box { padding: 12px 16px; }
.store-facts > box:first-child { padding-left: 0; }
.store-facts > box + box { border-left: 1px solid alpha(currentColor, .1); }
.store-preview { background: alpha(currentColor, .04); border-bottom: 1px solid alpha(currentColor, .1); }
.store-zone { min-height: 120px; transition: background 120ms ease-out; }
.store-zone:hover { background: alpha(currentColor, .06); }
.store-zone + .store-zone { border-left: 1px solid alpha(currentColor, .1); }
.store-using { padding: 6px 14px; border-radius: 999px; background: alpha(currentColor, .08); font-weight: 600; }
.store-dock { padding: 12px 16px; border-radius: 18px; background: alpha(currentColor, .06); }
.store-hero { padding: 0 40px; min-height: 168px; background: @window_fg_color; color: @window_bg_color; }
.store-hero-title { font-size: 36px; font-weight: 700; }
.store-hero-line { opacity: .72; }
row.store-choice { min-height: 56px; }
row.store-choice.picked { background: @window_fg_color; color: @window_bg_color; }
row.store-choice.picked .store-chip { border-color: alpha(currentColor, .3); }
";

/// How the 瀏覽器 page's banner fans its icons: how big, how far apart, how much each tilts
/// and drops from the middle one.
const FAN_ICON: i32 = 96;
const FAN_STEP: f32 = 78.0;
const FAN_TILT_DEGREES: f32 = 7.0;
const FAN_DROP: f32 = 12.0;
const FAN_ICONS: usize = 5;

struct Store {
    window: adw::ApplicationWindow,
    nav: adw::NavigationView,
    toasts: adw::ToastOverlay,
    sidebar: gtk::ListBox,
    updates_label: gtk::Label,
    /// What each sidebar row opens, by its index.
    rows: RefCell<Vec<Place>>,
}

#[derive(Clone)]
enum Place {
    Explore,
    Browsers,
    Installed,
    Updates,
    Look(Look),
    Source(&'static str),
    Repository(Repository),
}

fn main() -> glib::ExitCode {
    if std::env::args().any(|arg| arg == choice::FLAG) {
        return choice::run();
    }
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_startup(|_| nekoland_ui::style::load());
    let shown: Rc<RefCell<Weak<Store>>> = Rc::default();
    // The Dock and the app grid ask for an app to be removed by its desktop file's ID; a
    // Market already open is asked through its action.
    app.add_main_option(
        REMOVE_OPTION,
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::String,
        "移除桌面檔案 ID 所屬的 app",
        Some("ID"),
    );
    let remove = gio::SimpleAction::new(REMOVE_OPTION, Some(glib::VariantTy::STRING));
    remove.connect_activate(glib::clone!(
        #[weak]
        app,
        #[strong]
        shown,
        move |_, id| {
            if let Some(id) = id.and_then(|id| id.str()) {
                remove_launcher(&show(&app, &shown), id.to_string());
            }
        }
    ));
    app.add_action(&remove);
    app.connect_handle_local_options(|app, options| {
        let Some(id) = options.lookup::<String>(REMOVE_OPTION).ok().flatten() else {
            return -1;
        };
        if let Err(err) = app.register(gio::Cancellable::NONE) {
            eprintln!("nekoland-store: {err}");
            return 1;
        }
        app.activate_action(REMOVE_OPTION, Some(&id.to_variant()));
        // -1 goes on to run; a Market already open was asked, and this one is done.
        if app.is_remote() {
            0
        } else {
            -1
        }
    });
    app.connect_activate(glib::clone!(
        #[strong]
        shown,
        move |app| {
            show(app, &shown);
        }
    ));
    // Package files, from the command line, Files, or another program asking it to open them.
    app.connect_open(move |app, files, _| {
        let store = show(app, &shown);
        open_files(&store, files);
    });
    app.run()
}

/// The window, built the first time; the application holds the store while it runs.
fn show(app: &adw::Application, shown: &RefCell<Weak<Store>>) -> Rc<Store> {
    if let Some(store) = shown.borrow().upgrade() {
        store.window.present();
        return store;
    }
    let store = build(app);
    *shown.borrow_mut() = Rc::downgrade(&store);
    store
}

fn open_files(store: &Rc<Store>, files: &[gio::File]) {
    for file in files {
        match file.path() {
            Some(path) => store.nav.push(&deb_page(store, path)),
            None => store.toasts.add_toast(
                adw::Toast::builder()
                    .title(format!("無法讀取 {}", file.uri()))
                    .use_markup(false)
                    .build(),
            ),
        }
    }
}

fn load_css() {
    let css = gtk::CssProvider::new();
    css.load_from_string(&format!(
        "{CSS}.store-chip {{ border-radius: {}px; }}\n.store-screenshot, .store-hero, .store-feature {{ border-radius: {}px; }}\n.store-card, .store-strip {{ border-radius: {}px; }}\n.store-feature picture {{ border-radius: {}px; }}\n",
        radius::INNER,
        radius::WINDOW,
        radius::WELL,
        radius::INNER,
    ));
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
}

fn build(app: &adw::Application) -> Rc<Store> {
    load_css();

    let search = gtk::SearchEntry::builder()
        .placeholder_text("搜尋")
        // Each search asks every source at once; it waits for a pause in the typing.
        .search_delay(400)
        .margin_start(8)
        .margin_end(8)
        .margin_bottom(8)
        .build();
    let sidebar = gtk::ListBox::builder()
        .css_classes(["navigation-sidebar"])
        .build();
    let updates_label = gtk::Label::builder()
        .css_classes(["dim-label", "numeric"])
        .build();
    let sidebar_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    sidebar_box.append(&search);
    sidebar_box.append(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&sidebar)
            .build(),
    );
    let sidebar_view = adw::ToolbarView::new();
    sidebar_view.add_top_bar(&adw::HeaderBar::new());
    sidebar_view.set_content(Some(&sidebar_box));

    let nav = adw::NavigationView::new();
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&nav));
    let split = adw::NavigationSplitView::builder()
        .sidebar(
            &adw::NavigationPage::builder()
                .title("Market")
                .child(&sidebar_view)
                .build(),
        )
        .content(
            &adw::NavigationPage::builder()
                .title("Market")
                .child(&toasts)
                .build(),
        )
        .build();
    split::sidebar(&split, "store");
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Market")
        .default_width(1120)
        .default_height(760)
        .content(&split)
        .build();
    // A narrow window folds the sidebar away behind the content, as libadwaita does.
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        760.0,
        adw::LengthUnit::Sp,
    ));
    narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(narrow);

    let store = Rc::new(Store {
        window,
        nav,
        toasts,
        sidebar,
        updates_label,
        rows: RefCell::new(Vec::new()),
    });
    // Everything else holds the store weakly; the application keeps it while it runs.
    let kept = store.clone();
    app.connect_shutdown(move |_| drop(kept.rows.take()));
    fill_sidebar(&store);
    connect_places(&store, &split, &search);
    open_start(&store, &search);
    count_updates(&store);
    store.window.present();
    focus::let_fields_go(&store.window);
    store
}

/// Opens the page of the sidebar row chosen, or of what is searched for.
fn connect_places(store: &Rc<Store>, split: &adw::NavigationSplitView, search: &gtk::SearchEntry) {
    store.sidebar.connect_row_selected(glib::clone!(
        #[weak]
        store,
        #[weak]
        split,
        move |_, row| {
            let Some(row) = row else { return };
            let Some(place) = store.rows.borrow().get(row.index() as usize).cloned() else {
                return;
            };
            let page = match place {
                Place::Explore => explore_page(&store),
                Place::Browsers => browsers_page(&store),
                Place::Installed => installed_page(&store),
                Place::Updates => updates_page(&store),
                Place::Look(look) => look_page(&store, look),
                Place::Source(id) => source_page(&store, id),
                Place::Repository(repo) => repository_page(&store, repo),
            };
            store.nav.replace(&[page]);
            split.set_show_content(true);
        }
    ));
    search.connect_search_changed(glib::clone!(
        #[weak]
        store,
        #[weak]
        split,
        move |entry| {
            let query = entry.text().trim().to_string();
            if query.chars().count() < 2 {
                return;
            }
            store.sidebar.unselect_all();
            store.nav.replace(&[search_page(&store, &query)]);
            split.set_show_content(true);
        }
    ));
}

/// Opens the page the store was started on: a search, an app, or a sidebar row.
fn open_start(store: &Rc<Store>, search: &gtk::SearchEntry) {
    let start = std::env::var(PAGE_ENV).unwrap_or_default();
    if let Some(query) = start.strip_prefix("search:") {
        search.set_text(query);
    } else if let Some(query) = start.strip_prefix("app:") {
        let query = query.to_string();
        background(
            move || sources::search(&query).into_iter().next(),
            glib::clone!(
                #[weak]
                store,
                move |found: Option<App>| {
                    if let Some(app) = found {
                        store.nav.replace(&[detail_page(&store, app)]);
                    }
                }
            ),
        );
    } else {
        let at = match start.as_str() {
            "browsers" => 1,
            "installed" => 2,
            "updates" => 3,
            "icons" => 4,
            "cursors" => 5,
            other => other.parse().unwrap_or(0),
        };
        store.sidebar.select_row(store.sidebar.row_at_index(at).as_ref());
    }
}

fn fill_sidebar(store: &Rc<Store>) {
    while let Some(row) = store.sidebar.row_at_index(0) {
        store.sidebar.remove(&row);
    }
    let mut places = vec![Place::Explore, Place::Browsers, Place::Installed, Place::Updates];
    let row = |label: &str, end: Option<&gtk::Label>| {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        line.append(
            &gtk::Label::builder()
                .label(label)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build(),
        );
        if let Some(end) = end {
            line.append(end);
        }
        line
    };
    store.sidebar.append(&row("探索", None));
    store.sidebar.append(&row("瀏覽器", None));
    store.sidebar.append(&row("已安裝", None));
    store.sidebar.append(&row("更新", Some(&store.updates_label)));
    let first_look = places.len();
    for look in [Look::Icons, Look::Cursors] {
        store.sidebar.append(&row(look.name(), None));
        places.push(Place::Look(look));
    }
    let first_source = places.len();
    for (label, id) in STANDARD {
        store.sidebar.append(&row(label, None));
        places.push(Place::Source(id));
    }
    let repos = sources::repositories();
    let first_repo = places.len();
    for repo in repos {
        store.sidebar.append(&row(&repo.name, None));
        places.push(Place::Repository(repo));
    }
    let has_repos = places.len() > first_repo;
    store.sidebar.set_header_func(move |row, _| {
        let index = row.index() as usize;
        let title = if index == first_look {
            Some("外觀")
        } else if index == first_source {
            Some("來源")
        } else if index == first_repo && has_repos {
            Some("其他套件庫")
        } else {
            None
        };
        row.set_header(
            title
                .map(|title| {
                    gtk::Label::builder()
                        .label(title)
                        .xalign(0.0)
                        .css_classes(["caption", "dim-label"])
                        .margin_top(14)
                        .margin_start(10)
                        .margin_bottom(4)
                        .build()
                })
                .as_ref(),
        );
    });
    *store.rows.borrow_mut() = places;
}

/// Work off the main thread, and what to do with its result back on it.
fn background<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    glib::spawn_future_local(async move {
        match gio::spawn_blocking(work).await {
            Ok(value) => done(value),
            Err(_) => eprintln!("store: background work failed"),
        }
    });
}

fn count_updates(store: &Rc<Store>) {
    background(
        updates,
        glib::clone!(
            #[weak]
            store,
            move |found: Updates| {
                let count = found.count();
                store.updates_label.set_label(&if count > 0 {
                    count.to_string()
                } else {
                    String::new()
                });
            }
        ),
    );
}

// Pieces the pages share.

fn page(title: &str, content: &impl IsA<gtk::Widget>, end: Option<&gtk::Widget>) -> adw::NavigationPage {
    let header = adw::HeaderBar::new();
    if let Some(end) = end {
        header.pack_end(end);
    }
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    let clamp = adw::Clamp::builder()
        // No tightening below the maximum, so that the page's margin is PAGE_PAD on every page.
        .maximum_size(920)
        .tightening_threshold(920)
        .child(content)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&clamp)
        .build();
    view.set_content(Some(&scroller));
    adw::NavigationPage::builder().title(title).child(&view).build()
}

fn column() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(8)
        .margin_bottom(28)
        .margin_start(PAGE_PAD)
        .margin_end(PAGE_PAD)
        .build()
}

/// The page's side margin, and what a card and a strip keep between their edge and what is in them.
const PAGE_PAD: i32 = 28;
const CARD_PAD: i32 = 14;

fn loading() -> gtk::Widget {
    let line = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(48)
        .halign(gtk::Align::Center)
        .build();
    line.append(
        &gtk::Spinner::builder()
            .spinning(true)
            .width_request(28)
            .height_request(28)
            .build(),
    );
    line.append(
        &gtk::Label::builder()
            .label("載入中")
            .css_classes(["dim-label"])
            .build(),
    );
    line.upcast()
}

/// Nothing to show, as the other Nekoland programs say it: libadwaita's status page.
fn empty(icon: &str, title: &str, hint: &str) -> adw::StatusPage {
    let page = adw::StatusPage::builder()
        .icon_name(icon)
        .title(title)
        .css_classes(["compact"])
        .build();
    if !hint.is_empty() {
        page.set_description(Some(hint));
    }
    page
}

fn section(title: &str, end: &str) -> gtk::Box {
    let line = gtk::Box::builder().margin_top(6).build();
    line.append(
        &gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["store-section"])
            .build(),
    );
    if !end.is_empty() {
        line.append(
            &gtk::Label::builder()
                .label(end)
                .css_classes(["dim-label", "caption", "numeric"])
                .build(),
        );
    }
    line
}

/// An app's icon: its own file, its theme's, or the first letter of its name on a tile; the
/// tile gives way to the icon on the web, where there is one, once it is fetched.
fn icon(app: &App, size: i32) -> gtk::Widget {
    let local = local_icon(app, size);
    if app.icon.is_some() || app.icon_url.is_empty() || local.is::<gtk::Image>() {
        return local;
    }
    let holder = gtk::Box::builder()
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .build();
    let url = app.icon_url.clone();
    // Kept as a file, so that it is made into Nekoland's as an app's own icon is.
    let saved = web_icon_file(&url);
    if saved.is_file() {
        return own_icon(&saved, size);
    }
    if let Some(texture) = WEB_ICONS.with_borrow(|fetched| fetched.get(&url).cloned()) {
        holder.append(&gtk::Image::builder().paintable(&texture).pixel_size(size).build());
        return holder.upcast();
    }
    holder.append(&local);
    // Every tile of the same app waits on one fetch of its icon.
    let first = FETCHING.with_borrow_mut(|fetching| {
        let waiting = fetching.entry(url.clone()).or_default();
        waiting.push((holder.downgrade(), size));
        waiting.len() == 1
    });
    if first {
        let address = url.clone();
        background(
            move || sources::fetch(&address),
            move |bytes: Option<Vec<u8>>| {
                let waiting = FETCHING
                    .with_borrow_mut(|fetching| fetching.remove(&url))
                    .unwrap_or_default();
                let Some((bytes, texture)) = bytes.and_then(|bytes| {
                    let texture = gdk::Texture::from_bytes(&glib::Bytes::from(&bytes)).ok()?;
                    Some((bytes, texture))
                }) else {
                    return;
                };
                let saved = web_icon_file(&url);
                let kept = saved.parent().is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
                    && std::fs::write(&saved, &bytes).is_ok();
                WEB_ICONS.with_borrow_mut(|fetched| fetched.insert(url, texture.clone()));
                for (holder, size) in waiting {
                    let Some(holder) = holder.upgrade() else { continue };
                    if let Some(tile) = holder.first_child() {
                        holder.remove(&tile);
                    }
                    if kept {
                        holder.append(&own_icon(&saved, size));
                    } else {
                        holder.append(&gtk::Image::builder().paintable(&texture).pixel_size(size).build());
                    }
                }
            },
        );
    }
    holder.upcast()
}

thread_local! {
    /// Icons fetched from the web, by address, so each is fetched once while Market is open.
    static WEB_ICONS: RefCell<std::collections::HashMap<String, gdk::Texture>> = RefCell::default();
    /// The tiles, with their sizes, waiting on an icon being fetched.
    static FETCHING: RefCell<std::collections::HashMap<String, Vec<(glib::WeakRef<gtk::Box>, i32)>>> =
        RefCell::default();

    /// Where the Dock finds each icon name, as it is asked for, and where it looks.
    static DOCK_ICONS: (RefCell<std::collections::HashMap<String, Option<PathBuf>>>, Vec<PathBuf>, Vec<String>) = {
        let look = apps::Look::load();
        let themes = look.icon_themes().into_iter().map(String::from).collect();
        (RefCell::default(), apps::data_dirs(), themes)
    };
}

/// The icon the Dock shows for the first of `names` it has one for.
fn dock_icon(names: &[&str]) -> Option<PathBuf> {
    DOCK_ICONS.with(|(found, dirs, themes)| {
        let themes: Vec<&str> = themes.iter().map(String::as_str).collect();
        names.iter().find_map(|name| {
            found
                .borrow_mut()
                .entry(name.to_string())
                .or_insert_with(|| apps::find_icon(dirs, &themes, name))
                .clone()
        })
    })
}

thread_local! {
    /// Whether Appearance's switch has other apps' icons made into Nekoland's, which Market
    /// then does for the apps it shows too.
    static RESTYLES: bool = !themes::converted_icons().is_empty();
    /// Icons waiting to be made into Nekoland's, each with where it is shown and how large.
    static TO_RESTYLE: RefCell<Vec<(PathBuf, glib::WeakRef<gtk::Box>, i32)>> = RefCell::default();
}

/// Where the Nekoland icon made from the icon file `source` is kept: in the cache, not the
/// icon theme, as the app is not installed. nekoland-conform-icons names it after the file
/// without .svg or .png.
// shortcut: made once, not again when icon-overrides.json changes; delete the folder to redo them.
fn restyled(source: &Path) -> PathBuf {
    let name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = name
        .strip_suffix(".svg")
        .or_else(|| name.strip_suffix(".png"))
        .unwrap_or(&name);
    restyled_dir().join(format!("{name}.svg"))
}

fn restyled_dir() -> PathBuf {
    glib::user_cache_dir().join("nekoland/market-icons")
}

/// Makes `source` into a Nekoland icon and shows it in `holder`; the icons asked for while
/// a page is built are made together, by one run of the tool.
fn restyle_later(source: PathBuf, holder: &gtk::Box, size: i32) {
    let first = TO_RESTYLE.with_borrow_mut(|queued| {
        queued.push((source, holder.downgrade(), size));
        queued.len() == 1
    });
    if !first {
        return;
    }
    glib::idle_add_local_once(|| {
        let queued = TO_RESTYLE.take();
        let mut sources: Vec<PathBuf> = queued.iter().map(|(source, _, _)| source.clone()).collect();
        sources.sort();
        sources.dedup();
        background(
            move || {
                let tool = program::path("nekoland-conform-icons");
                std::process::Command::new(&tool)
                    .arg("--out")
                    .arg(restyled_dir())
                    .args(&sources)
                    .stdout(std::process::Stdio::null())
                    .status()
                    .inspect_err(|err| eprintln!("{}: {err}", tool.display()))
            },
            move |_| {
                for (source, holder, size) in queued {
                    let (Some(holder), made) = (holder.upgrade(), restyled(&source)) else {
                        continue;
                    };
                    if !made.is_file() {
                        continue;
                    }
                    while let Some(child) = holder.first_child() {
                        holder.remove(&child);
                    }
                    holder.append(
                        &gtk::Image::builder()
                            .file(made.to_string_lossy())
                            .pixel_size(size)
                            .build(),
                    );
                }
            },
        );
    });
}

/// The icon file at `path`, or Nekoland's made from it when Appearance's switch has other
/// apps' icons made into Nekoland's: its own until that is made.
fn own_icon(path: &Path, size: i32) -> gtk::Widget {
    let own = gtk::Image::builder()
        .file(path.to_string_lossy())
        .pixel_size(size)
        .build();
    if !RESTYLES.with(|on| *on) {
        return own.upcast();
    }
    let made = restyled(path);
    if made.is_file() {
        return gtk::Image::builder()
            .file(made.to_string_lossy())
            .pixel_size(size)
            .build()
            .upcast();
    }
    let holder = gtk::Box::builder()
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .build();
    holder.append(&own);
    restyle_later(path.to_path_buf(), &holder, size);
    holder.upcast()
}

/// Where the icon fetched from `url` is kept: named after the address, as stores name their
/// icons alike (icon.png), with the address's extension, which GdkPixbuf reads it by.
fn web_icon_file(url: &str) -> PathBuf {
    let name = glib::compute_checksum_for_string(glib::ChecksumType::Sha1, url).unwrap_or_default();
    let extension = Path::new(url.split(['?', '#']).next().unwrap_or(url))
        .extension()
        .and_then(|extension| extension.to_str())
        .filter(|extension| extension.len() <= 4)
        .unwrap_or("png");
    glib::user_cache_dir()
        .join("nekoland/market-web-icons")
        .join(format!("{name}.{extension}"))
}

fn local_icon(app: &App, size: i32) -> gtk::Widget {
    let names: Vec<&str> = [app.icon_name.as_str(), app.key.as_str()]
        .into_iter()
        .chain(app.offers.iter().map(|offer| offer.id.as_str()))
        .filter(|name| !name.is_empty() && !name.starts_with('/'))
        .collect();
    if let Some(path) = dock_icon(&names) {
        return gtk::Image::builder()
            .file(path.to_string_lossy())
            .pixel_size(size)
            .build()
            .upcast();
    }
    if let Some(path) = &app.icon {
        return own_icon(path, size);
    }
    let themed = gdk::Display::default().is_some_and(|display| {
        !app.icon_name.is_empty() && gtk::IconTheme::for_display(&display).has_icon(&app.icon_name)
    });
    if themed {
        return gtk::Image::builder()
            .icon_name(&app.icon_name)
            .pixel_size(size)
            .build()
            .upcast();
    }
    let tile = gtk::Box::builder()
        .width_request(size)
        .height_request(size)
        .css_classes(["store-tile"])
        .valign(gtk::Align::Center)
        .halign(gtk::Align::Start)
        .build();
    // The letter's expanding would otherwise stretch the tile across its row and page.
    tile.set_hexpand(false);
    tile.set_vexpand(false);
    let letter = app.name.chars().next().map(|c| c.to_string()).unwrap_or_default();
    let label = gtk::Label::builder()
        .label(letter)
        .hexpand(true)
        .vexpand(true)
        .build();
    label.set_attributes(Some(&{
        let attrs = gtk::pango::AttrList::new();
        attrs.insert(gtk::pango::AttrSize::new_size_absolute(
            size * gtk::pango::SCALE * 2 / 5,
        ));
        attrs
    }));
    tile.append(&label);
    tile.upcast()
}

fn chip(text: &str, installed: bool) -> gtk::Label {
    let label = gtk::Label::builder()
        .label(text)
        .css_classes(["store-chip"])
        .valign(gtk::Align::Center)
        .build();
    if installed {
        label.add_css_class("installed");
    }
    label
}

/// A short name for where an offer is, for the chips on lists.
fn place_name(offer: &Offer) -> String {
    match offer.kind {
        Some(Kind::Apt) if offer.origin == sources::UBUNTU => "apt".into(),
        Some(Kind::Brew) => "brew".into(),
        Some(Kind::Snap) => "Snap".into(),
        _ => offer.origin.clone(),
    }
}

/// A list of apps, each opening its page.
fn app_list(
    store: &Rc<Store>,
    apps: Vec<App>,
    line: impl Fn(&App) -> String,
    end: impl Fn(&App) -> Option<gtk::Widget>,
) -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    for app in apps {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&app.name))
            .subtitle(glib::markup_escape_text(&line(&app)))
            .activatable(true)
            .build();
        row.set_subtitle_lines(1);
        row.add_prefix(&icon(&app, 40));
        if app.cli {
            row.add_css_class("store-mono-title");
        }
        if let Some(end) = end(&app) {
            row.add_suffix(&end);
        }
        let app = Rc::new(app);
        row.connect_activated(glib::clone!(
            #[weak]
            store,
            move |_| store.nav.push(&detail_page(&store, (*app).clone()))
        ));
        list.append(&row);
    }
    list
}

/// Apps as a table, each its name over its summary, then its version, where it is from and
/// its size in columns that line up under a head row; each row opens the app's page.
fn app_table(store: &Rc<Store>, apps: Vec<App>, with_source: bool) -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    let groups: [gtk::SizeGroup; 3] =
        std::array::from_fn(|_| gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal));
    let cell = |text: &str, at: usize, chars: i32| {
        let label = gtk::Label::builder()
            .label(text)
            .xalign(0.0)
            .width_chars(chars)
            .max_width_chars(chars + 4)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label", "numeric"])
            .build();
        groups[at].add_widget(&label);
        label
    };
    // An ActionRow's suffixes are 6 apart inside its 12 of padding; the head's cells match.
    let head = gtk::Box::builder()
        .spacing(6)
        .margin_start(CARD_PAD)
        .margin_end(12)
        .css_classes(["store-head-row"])
        .build();
    head.append(
        &gtk::Label::builder()
            .label("名稱")
            .xalign(0.0)
            .hexpand(true)
            .build(),
    );
    head.append(&cell("版本", 0, 10));
    if with_source {
        head.append(&cell("來源", 1, 8));
    }
    head.append(&cell("大小", 2, 7));
    list.append(
        &gtk::ListBoxRow::builder()
            .activatable(false)
            .selectable(false)
            .child(&head)
            .build(),
    );
    // Where some are installed and some not, the installed say so.
    let mixed = apps.iter().any(|app| app.installed().is_none());
    for app in apps {
        let offer = app.installed().unwrap_or(&app.offers[0]).clone();
        let mut line = if app.summary.is_empty() {
            app.developer.clone()
        } else {
            app.summary.clone()
        };
        if mixed && app.installed().is_some() {
            line = [line.as_str(), "已安裝"]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
        }
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&app.name))
            .subtitle(glib::markup_escape_text(&line))
            .activatable(true)
            .build();
        row.set_subtitle_lines(1);
        row.add_prefix(&icon(&app, 40));
        if app.cli {
            row.add_css_class("store-mono-title");
        }
        let version = offer.installed.clone().unwrap_or_else(|| offer.version.clone());
        row.add_suffix(&cell(&or_dash(&version), 0, 10));
        if with_source {
            let place = gtk::Box::builder().valign(gtk::Align::Center).build();
            place.append(&chip(&place_name(&offer), false));
            groups[1].add_widget(&place);
            row.add_suffix(&place);
        }
        row.add_suffix(&cell(&or_dash(&offer.size), 2, 7));
        let app = Rc::new(app);
        row.connect_activated(glib::clone!(
            #[weak]
            store,
            move |_| store.nav.push(&detail_page(&store, (*app).clone()))
        ));
        list.append(&row);
    }
    list
}

/// A search result's end: the places that have it, and the same pill as its card.
fn chips_and_pill(app: &App) -> gtk::Widget {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    line.append(&chips(app));
    line.append(&get_pill(app));
    line.upcast()
}

fn chips(app: &App) -> gtk::Widget {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    for offer in &app.offers {
        line.append(&chip(&place_name(offer), offer.installed.is_some()));
    }
    line.upcast()
}

// Explore.

fn explore_page(store: &Rc<Store>) -> adw::NavigationPage {
    let content = column();
    // Joined toggle buttons are a toggle group in Nekoland's look.
    let chooser = gtk::Box::builder()
        .css_classes(["linked"])
        .halign(gtk::Align::Start)
        .build();
    let grid_holder = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.append(&chooser);
    content.append(&updates_strip(store));
    content.append(&grid_holder);
    let mut first: Option<gtk::ToggleButton> = None;
    for (label, category, known) in CATEGORIES {
        let button = gtk::ToggleButton::builder().label(label).build();
        if let Some(first) = &first {
            button.set_group(Some(first));
        }
        button.connect_toggled(glib::clone!(
            #[weak]
            store,
            #[weak]
            grid_holder,
            move |button| {
                if !button.is_active() {
                    return;
                }
                show_category(&store, &grid_holder, label, category, known);
            }
        ));
        chooser.append(&button);
        first.get_or_insert(button);
    }
    let page = page("探索", &content, None);
    if let Some(first) = first {
        first.set_active(true);
    }
    page
}

/// A line, while updates wait, that opens the Updates page; its count is the sidebar's.
fn updates_strip(store: &Rc<Store>) -> gtk::Widget {
    let strip = gtk::Box::builder()
        .spacing(12)
        .css_classes(["store-strip"])
        .build();
    let text = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["heading"])
        .build();
    let open = gtk::Button::builder().css_classes(["flat"]).label("查看").build();
    strip.append(&text);
    strip.append(&open);
    store
        .updates_label
        .bind_property("label", &text, "label")
        .transform_to(|_, count: String| Some(format!("{count} 個更新可用")))
        .sync_create()
        .build();
    store
        .updates_label
        .bind_property("label", &strip, "visible")
        .transform_to(|_, count: String| Some(!count.is_empty()))
        .sync_create()
        .build();
    open.connect_clicked(glib::clone!(
        #[weak]
        store,
        move |_| store
            .sidebar
            .select_row(store.sidebar.row_at_index(UPDATES_ROW).as_ref())
    ));
    strip.upcast()
}

/// Where the Updates page is in the sidebar.
const UPDATES_ROW: i32 = 3;

/// The pill at a card's end: what the app's page offers.
fn get_pill(app: &App) -> gtk::Label {
    let installed = app.installed().is_some();
    let pill = gtk::Label::builder()
        .label(if installed { "已安裝" } else { "取得" })
        .valign(gtk::Align::Center)
        .css_classes(["store-get"])
        .build();
    if installed {
        pill.add_css_class("installed");
    }
    pill
}

/// The first app of a category, large, in ink, with its picture beside it.
fn feature(store: &Rc<Store>, app: App) -> gtk::Widget {
    let card = gtk::Box::builder()
        .spacing(24)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["store-feature"])
        .build();
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .hexpand(true)
        .build();
    text.append(
        &gtk::Label::builder()
            .label("精選")
            .xalign(0.0)
            .css_classes(["store-feature-kicker"])
            .build(),
    );
    let who = gtk::Box::builder().spacing(16).margin_top(8).build();
    who.append(&icon(&app, 76));
    let names = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .valign(gtk::Align::Center)
        .build();
    names.append(
        &gtk::Label::builder()
            .label(&app.name)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["store-feature-title"])
            .build(),
    );
    names.append(
        &gtk::Label::builder()
            .label(&app.summary)
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(36)
            .lines(2)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["store-feature-line"])
            .build(),
    );
    who.append(&names);
    text.append(&who);
    let go = gtk::Box::builder().spacing(12).margin_top(14).build();
    go.append(&get_pill(&app));
    go.append(
        &gtk::Label::builder()
            .label(format!("{} 個來源", app.offers.len()))
            .css_classes(["store-feature-line"])
            .build(),
    );
    text.append(&go);
    card.append(&text);
    if !app.screenshot.is_empty() {
        let shot = web_picture(&app.screenshot, 150);
        shot.set_width_request(260);
        shot.set_valign(gtk::Align::End);
        card.append(&shot);
    }
    let click = gtk::GestureClick::new();
    click.connect_released(glib::clone!(
        #[weak]
        store,
        move |_, _, _, _| store.nav.push(&detail_page(&store, app.clone()))
    ));
    card.add_controller(click);
    card.set_cursor_from_name(Some("pointer"));
    card.upcast()
}

fn show_category(
    store: &Rc<Store>,
    holder: &gtk::Box,
    title: &'static str,
    category: &'static str,
    known: &'static [&'static str],
) {
    while let Some(child) = holder.first_child() {
        holder.remove(&child);
    }
    holder.append(&loading());
    background(
        move || sources::category(category, known),
        glib::clone!(
            #[weak]
            store,
            #[weak]
            holder,
            move |mut apps: Vec<App>| {
                while let Some(child) = holder.first_child() {
                    holder.remove(&child);
                }
                if apps.is_empty() {
                    holder.append(&empty("system-software-install-symbolic", "沒有軟體", ""));
                    return;
                }
                holder.append(&feature(&store, apps.remove(0)));
                if !apps.is_empty() {
                    holder.append(&section(title, &format!("{} 個", apps.len())));
                    holder.append(&card_grid(&store, apps, None));
                }
            }
        ),
    );
}

/// An app's card; `default` marks the default browser, which opens rather than installs.
fn card(store: &Rc<Store>, app: App, default: bool) -> gtk::Widget {
    let button = gtk::Button::builder().css_classes(["card", "store-card"]).build();
    let line = gtk::Box::builder()
        .spacing(12)
        .margin_top(CARD_PAD)
        .margin_bottom(CARD_PAD)
        .margin_start(CARD_PAD)
        .margin_end(CARD_PAD)
        .build();
    line.append(&icon(&app, 52));
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    // A grid lays its cards out at their natural width, so the labels ask for little and
    // ellipsize in whatever the card is given: three fit a row in Market's first size.
    text.append(
        &gtk::Label::builder()
            .label(&app.name)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(10)
            .css_classes(["heading"])
            .build(),
    );
    text.append(
        &gtk::Label::builder()
            .label(&app.summary)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(12)
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    text.append(&card_chips(&app, default));
    line.append(&text);
    let pill = get_pill(&app);
    if default {
        pill.set_label("開啟");
        pill.remove_css_class("installed");
    }
    line.append(&pill);
    button.set_child(Some(&line));
    button.connect_clicked(glib::clone!(
        #[weak]
        store,
        move |_| store.nav.push(&detail_page(&store, app.clone()))
    ));
    button.upcast()
}

/// A card's places, after 預設 on the default browser's: past two, the first and how many
/// more. They take no width of their own, so that one card with long names does not widen
/// every card in its grid; what does not fit is cut off.
fn card_chips(app: &App, default: bool) -> gtk::Widget {
    let shown = gtk::Box::builder().spacing(4).halign(gtk::Align::Start).build();
    if default {
        shown.append(&chip("預設", true));
    }
    let more = app.offers.len().saturating_sub(1);
    let take = if app.offers.len() > 2 { 1 } else { 2 };
    for offer in app.offers.iter().take(take) {
        shown.append(&chip(&place_name(offer), offer.installed.is_some()));
    }
    if app.offers.len() > 2 {
        shown.append(&chip(&format!("+{more}"), false));
    }
    // An empty chip, unseen, gives the row its height and nothing of its width.
    let height = chip("", false);
    height.set_opacity(0.0);
    let places = gtk::Overlay::builder().child(&height).margin_top(6).build();
    places.add_overlay(&shown);
    places.set_clip_overlay(&shown, true);
    places.upcast()
}

// Browsers: Nekoland comes with none.

fn browsers_page(store: &Rc<Store>) -> adw::NavigationPage {
    let content = column();
    let fan = gtk::Fixed::builder().valign(gtk::Align::Center).build();
    content.append(&browsers_hero(&fan));
    let grid_holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    grid_holder.append(&loading());
    content.append(&grid_holder);
    background(
        browsers::available,
        glib::clone!(
            #[weak]
            store,
            #[weak]
            grid_holder,
            #[weak]
            fan,
            move |apps: Vec<App>| {
                while let Some(child) = grid_holder.first_child() {
                    grid_holder.remove(&child);
                }
                if apps.is_empty() {
                    grid_holder.append(&empty("web-browser-symbolic", "沒有可安裝的瀏覽器", ""));
                    return;
                }
                fill_fan(&fan, &apps);
                let default = web::default().and_then(|app| app.id());
                let default = apps
                    .iter()
                    .find(|app| {
                        default.is_some()
                            && app.installed().and_then(browsers::entry_of).and_then(|e| e.id()) == default
                    })
                    .map(|app| app.key.clone());
                grid_holder.append(&card_grid(&store, apps, default.as_deref()));
            }
        ),
    );
    page("瀏覽器", &content, None)
}

/// The banner: what the default browser is, and the browsers fanned out.
fn browsers_hero(fan: &gtk::Fixed) -> gtk::Widget {
    let hero = gtk::Box::builder()
        .css_classes(["store-hero"])
        .spacing(24)
        .build();
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .spacing(10)
        .build();
    text.append(
        &gtk::Label::builder()
            .label("網頁瀏覽器")
            .xalign(0.0)
            .css_classes(["store-hero-title"])
            .build(),
    );
    text.append(
        &gtk::Label::builder()
            .label(browser_state())
            .xalign(0.0)
            .css_classes(["store-hero-line"])
            .build(),
    );
    hero.append(&text);
    hero.append(fan);
    hero.upcast()
}

fn browser_state() -> String {
    match web::default() {
        Some(app) => format!("預設：{}", app.display_name()),
        None if web::installed().is_empty() => "尚未安裝".into(),
        None => "未設定預設".into(),
    }
}

/// The first browsers' icons side by side, each tilted away from the middle one, which is
/// drawn last so that it lies on top.
fn fill_fan(fan: &gtk::Fixed, apps: &[App]) {
    let shown = &apps[..apps.len().min(FAN_ICONS)];
    let middle = (shown.len() as f32 - 1.0) / 2.0;
    let half = FAN_ICON as f32 / 2.0;
    let mut order: Vec<usize> = (0..shown.len()).collect();
    order.sort_by(|a, b| (*b as f32 - middle).abs().total_cmp(&(*a as f32 - middle).abs()));
    for at in order {
        let offset = at as f32 - middle;
        let widget = icon(&shown[at], FAN_ICON);
        fan.put(&widget, 0.0, 0.0);
        let transform = gtk::gsk::Transform::new()
            .translate(&gtk::graphene::Point::new(
                at as f32 * FAN_STEP + half,
                offset.abs() * FAN_DROP + half + FAN_DROP,
            ))
            .rotate(offset * FAN_TILT_DEGREES)
            .translate(&gtk::graphene::Point::new(-half, -half));
        fan.set_child_transform(&widget, Some(&transform));
    }
    let reach = (shown.len() as f32 - 1.0) * FAN_STEP + FAN_ICON as f32;
    fan.set_size_request(
        reach as i32,
        (FAN_ICON as f32 + middle * FAN_DROP * 2.0 + FAN_DROP) as i32,
    );
}

/// `default` is the key of the default browser's app, on the browsers page.
fn card_grid(store: &Rc<Store>, apps: Vec<App>, default: Option<&str>) -> gtk::FlowBox {
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .min_children_per_line(2)
        .max_children_per_line(3)
        .column_spacing(10)
        .row_spacing(10)
        .homogeneous(true)
        .css_classes(["store-grid"])
        .build();
    for app in apps {
        let is_default = default == Some(app.key.as_str());
        grid.append(&card(store, app, is_default));
    }
    grid
}

// Looks: icon and cursor themes.

/// Common applications, by the names icon themes draw them under, for a theme's card.
const SAMPLE_ICONS: [&[&str]; 6] = [
    &["system-file-manager", "org.gnome.Nautilus", "folder"],
    &["utilities-terminal", "org.gnome.Terminal", "terminal"],
    &["web-browser", "firefox", "org.mozilla.firefox"],
    &["accessories-text-editor", "org.gnome.TextEditor", "text-editor"],
    &["multimedia-audio-player", "rhythmbox", "audio-x-generic"],
    &["internet-mail", "thunderbird", "mail-client"],
];

const FOLDERS: [(&str, &str); 5] = [
    ("家目錄", "user-home"),
    ("文件", "folder-documents"),
    ("下載", "folder-download"),
    ("圖片", "folder-pictures"),
    ("音樂", "folder-music"),
];

/// An icon theme looked up on its own, not the one the window uses.
fn icon_theme(name: &str) -> gtk::IconTheme {
    let theme = gtk::IconTheme::new();
    let dirs = themes::dirs();
    theme.set_search_path(&dirs.iter().map(PathBuf::as_path).collect::<Vec<_>>());
    theme.set_theme_name(Some(name));
    theme
}

/// The first of `names` the theme draws.
fn themed(theme: &gtk::IconTheme, names: &[&str], size: i32) -> Option<gtk::Image> {
    let name = names.iter().find(|name| theme.has_icon(name))?;
    let paintable = theme.lookup_icon(
        name,
        &[],
        size,
        2,
        gtk::TextDirection::None,
        gtk::IconLookupFlags::empty(),
    );
    Some(
        gtk::Image::builder()
            .paintable(&paintable)
            .pixel_size(size)
            .build(),
    )
}

fn cursor_image(frame: &pling::Frame, size: i32) -> gtk::Image {
    gtk::Image::builder()
        .paintable(&frame.texture())
        .pixel_size(size)
        .build()
}

/// A picture from the web, which goes away if it cannot be fetched.
fn web_picture(url: &str, height: i32) -> gtk::Picture {
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .height_request(height)
        .build();
    let url = url.to_string();
    background(
        move || sources::fetch(&url),
        glib::clone!(
            #[weak]
            picture,
            move |bytes: Option<Vec<u8>>| match bytes
                .and_then(|bytes| gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)).ok())
            {
                Some(texture) => picture.set_paintable(Some(&texture)),
                None => picture.set_visible(false),
            }
        ),
    );
    picture
}

/// The top of a theme's card: its cursors or icons when it is here, else Pling's picture.
fn theme_preview(theme: &Theme) -> gtk::Widget {
    let strip = gtk::Box::builder()
        .spacing(14)
        .height_request(92)
        .halign(gtk::Align::Fill)
        .css_classes(["store-preview"])
        .build();
    let inner = gtk::Box::builder()
        .spacing(if theme.look == Look::Cursors { 14 } else { 8 })
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    strip.append(&inner);
    let here = theme
        .folders
        .first()
        .and_then(|folder| pling::folder_path(folder));
    match (here, theme.look) {
        (Some(path), Look::Cursors) => {
            for frame in pling::shapes(&path, 48).into_iter().flatten() {
                inner.append(&cursor_image(&frame, 26));
            }
        }
        (Some(_), Look::Icons) => {
            let icons = icon_theme(&theme.folders[0]);
            for names in SAMPLE_ICONS {
                if let Some(image) = themed(&icons, names, 28) {
                    inner.append(&image);
                }
            }
        }
        (None, _) => {
            if let Some(url) = theme.previews.first() {
                // Over the strip, so that the picture's own width does not widen the card.
                strip.remove(&inner);
                let over = gtk::Overlay::builder().child(&inner).hexpand(true).build();
                over.add_overlay(&web_picture(url, 92));
                strip.append(&over);
            }
        }
    }
    strip.set_overflow(gtk::Overflow::Hidden);
    strip.upcast()
}

fn theme_card(store: &Rc<Store>, theme: Theme, using: &str) -> gtk::Widget {
    let button = gtk::Button::builder()
        .css_classes(["card", "store-theme"])
        .overflow(gtk::Overflow::Hidden)
        .build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&theme_preview(&theme));
    let meta = gtk::Box::builder()
        .spacing(8)
        .margin_top(10)
        .margin_bottom(12)
        .margin_start(14)
        .margin_end(12)
        .build();
    // The labels' widths are capped, since the grid makes every card as wide as its widest.
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .hexpand(true)
        .build();
    text.append(
        &gtk::Label::builder()
            .label(&theme.name)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(16)
            .css_classes(["heading"])
            .build(),
    );
    if !theme.author.is_empty() {
        text.append(
            &gtk::Label::builder()
                .label(&theme.author)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(16)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
    }
    meta.append(&text);
    // The same pill as an app's card: what the theme's page offers.
    let (said, here) = if theme.folders.iter().any(|folder| folder == using) {
        ("使用中", true)
    } else if theme.folders.is_empty() {
        ("安裝", false)
    } else {
        ("套用", false)
    };
    let pill = gtk::Label::builder()
        .label(said)
        .valign(gtk::Align::Center)
        .css_classes(["store-get"])
        .build();
    if here {
        pill.add_css_class("installed");
    }
    meta.append(&pill);
    body.append(&meta);
    button.set_child(Some(&body));
    button.connect_clicked(glib::clone!(
        #[weak]
        store,
        move |_| store.nav.push(&theme_page(&store, theme.clone()))
    ));
    button.upcast()
}

fn theme_grid(store: &Rc<Store>, found: Vec<Theme>, using: &str) -> gtk::FlowBox {
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .min_children_per_line(2)
        .max_children_per_line(3)
        .column_spacing(12)
        .row_spacing(12)
        .homogeneous(true)
        .css_classes(["store-grid"])
        .build();
    for theme in found {
        grid.append(&theme_card(store, theme, using));
    }
    grid
}

fn look_page(store: &Rc<Store>, look: Look) -> adw::NavigationPage {
    let content = column();
    let page = page(look.name(), &content, None);
    // Which of the two the page shows, kept while it is refilled.
    let showing_local = Rc::new(Cell::new(false));
    // Filled each time it is shown, so that coming back from a theme shows what changed there.
    page.connect_shown(glib::clone!(
        #[weak]
        store,
        #[weak]
        content,
        #[strong]
        showing_local,
        move |_| {
            if content.first_child().is_none() {
                content.append(&loading());
            }
            background(
                move || (pling::local(look), pling::current(look), pling::popular(look)),
                glib::clone!(
                    #[weak]
                    store,
                    #[weak]
                    content,
                    #[strong]
                    showing_local,
                    move |(local, using, popular): (Vec<Theme>, String, Option<Vec<Theme>>)| {
                        while let Some(child) = content.first_child() {
                            content.remove(&child);
                        }
                        let (bar, popular_tab, local_tab) = look_tabs(local.len());
                        content.append(&bar);
                        let popular_view: gtk::Widget = match popular {
                            None => offline(&store, look).upcast(),
                            Some(found) if found.is_empty() => {
                                empty("preferences-desktop-appearance-symbolic", "沒有主題", "").upcast()
                            }
                            Some(found) => theme_grid(&store, found, &using).upcast(),
                        };
                        let local_view: gtk::Widget = theme_grid(&store, local, &using).upcast();
                        for (tab, view) in [(&popular_tab, &popular_view), (&local_tab, &local_view)] {
                            tab.bind_property("active", view, "visible").sync_create().build();
                            content.append(view);
                        }
                        if showing_local.get() {
                            local_tab.set_active(true);
                        }
                        local_tab.connect_toggled(glib::clone!(
                            #[strong]
                            showing_local,
                            move |tab| showing_local.set(tab.is_active())
                        ));
                    }
                ),
            );
        }
    ));
    page
}

/// A look page's top line: 熱門 and 已安裝 as a toggle group, and where the themes come from.
fn look_tabs(installed: usize) -> (gtk::Box, gtk::ToggleButton, gtk::ToggleButton) {
    let bar = gtk::Box::builder().spacing(12).build();
    let tabs = gtk::Box::builder()
        .css_classes(["linked"])
        .halign(gtk::Align::Start)
        .hexpand(true)
        .build();
    let popular = gtk::ToggleButton::builder().label("熱門").active(true).build();
    let local = gtk::ToggleButton::builder()
        .label(format!("已安裝　{installed}"))
        .group(&popular)
        .build();
    tabs.append(&popular);
    tabs.append(&local);
    bar.append(&tabs);
    bar.append(
        &gtk::Label::builder()
            .label("來自 gnome-look.org")
            .css_classes(["dim-label", "caption"])
            .build(),
    );
    (bar, popular, local)
}

/// Pling could not be reached; 重試 asks again.
fn offline(store: &Rc<Store>, look: Look) -> adw::StatusPage {
    let retry = gtk::Button::builder()
        .label("重試")
        .halign(gtk::Align::Center)
        .css_classes(["pill"])
        .build();
    retry.connect_clicked(glib::clone!(
        #[weak]
        store,
        move |_| store.nav.replace(&[look_page(&store, look)])
    ));
    let page = empty("network-offline-symbolic", "無法連線到 Pling", "");
    page.set_child(Some(&retry));
    page
}

struct ThemeDetail {
    theme: RefCell<Theme>,
    /// The file to install, or once installed the folder to apply, by its index.
    picked: Cell<usize>,
    busy: Cell<bool>,
    using: RefCell<String>,
    /// Counts the hero's loads, so that a slow one for an earlier pick is dropped.
    round: Cell<u32>,
    tile: gtk::Box,
    actions: gtk::Box,
    hero: gtk::Box,
    facts: gtk::Box,
}

fn theme_page(store: &Rc<Store>, theme: Theme) -> adw::NavigationPage {
    let content = column();
    let head = gtk::Box::builder()
        .spacing(18)
        .margin_top(8)
        .margin_bottom(8)
        .build();
    let tile = gtk::Box::builder()
        .width_request(72)
        .height_request(72)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["store-tile"])
        .build();
    head.append(&tile);
    let names = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .spacing(2)
        .build();
    names.append(
        &gtk::Label::builder()
            .label(&theme.name)
            .xalign(0.0)
            .wrap(true)
            .css_classes(["store-name"])
            .build(),
    );
    let byline = [theme.author.as_str(), theme.look.name()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    names.append(
        &gtk::Label::builder()
            .label(&byline)
            .xalign(0.0)
            .css_classes(["dim-label"])
            .build(),
    );
    head.append(&names);
    let actions = gtk::Box::builder().spacing(8).valign(gtk::Align::Center).build();
    head.append(&actions);
    content.append(&head);
    let hero = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.append(&hero);
    let facts = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&facts);
    if !theme.description.is_empty() {
        // Pling's descriptions run long, a line each paragraph; the label's own limit counts only wrapped lines.
        let description: Vec<&str> = theme.description.lines().take(6).collect();
        content.append(
            &gtk::Label::builder()
                .label(description.join("\n"))
                .xalign(0.0)
                .halign(gtk::Align::Start)
                .wrap(true)
                .max_width_chars(80)
                .lines(8)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["dim-label"])
                .build(),
        );
    }
    let title = theme.name.clone();
    let look = theme.look;
    let detail = Rc::new(ThemeDetail {
        theme: RefCell::new(theme),
        picked: Cell::new(0),
        busy: Cell::new(false),
        using: RefCell::new(String::new()),
        round: Cell::new(0),
        tile,
        actions,
        hero,
        facts,
    });
    render_theme(store, &detail);
    show_hero(&detail);
    let page = page(&title, &content, None);
    page.connect_destroy(glib::clone!(
        #[strong]
        detail,
        move |_| {
            let _ = &detail;
        }
    ));
    background(
        move || pling::current(look),
        glib::clone!(
            #[weak]
            store,
            #[weak]
            detail,
            move |using: String| {
                *detail.using.borrow_mut() = using;
                render_theme(&store, &detail);
            }
        ),
    );
    page
}

fn render_theme(store: &Rc<Store>, detail: &Rc<ThemeDetail>) {
    for holder in [&detail.actions, &detail.facts] {
        while let Some(child) = holder.first_child() {
            holder.remove(&child);
        }
    }
    let theme = detail.theme.borrow();
    let pick = glib::clone!(
        #[weak]
        store,
        #[weak]
        detail,
        move |at| {
            detail.picked.set(at);
            render_theme(&store, &detail);
            show_hero(&detail);
        }
    );
    if detail.busy.get() {
        detail.actions.append(&working(None));
    } else if !theme.folders.is_empty() {
        let at = detail.picked.get().min(theme.folders.len() - 1);
        let folder = theme.folders[at].clone();
        let using = detail.using.borrow().clone();
        if theme.folders.len() > 1 {
            detail.actions.append(&chooser(&theme.folders, at, pick));
        }
        if !theme.system && !theme.folders.contains(&using) {
            let remove = gtk::Button::builder().css_classes(["flat"]).label("移除").build();
            remove.connect_clicked(glib::clone!(
                #[weak]
                store,
                #[weak]
                detail,
                move |_| remove_theme(&store, &detail)
            ));
            detail.actions.append(&remove);
        }
        if folder == using {
            detail.actions.append(
                &gtk::Label::builder()
                    .label("使用中")
                    .css_classes(["store-using"])
                    .build(),
            );
        } else {
            let apply = gtk::Button::builder()
                .label("套用")
                .css_classes(["suggested-action", "pill"])
                .build();
            apply.connect_clicked(glib::clone!(
                #[weak]
                store,
                #[weak]
                detail,
                move |_| apply_theme(&store, &detail, folder.clone())
            ));
            detail.actions.append(&apply);
        }
    } else if !theme.files.is_empty() {
        let at = detail.picked.get().min(theme.files.len() - 1);
        if theme.files.len() > 1 {
            let names: Vec<String> = theme.files.iter().map(|file| file.name.clone()).collect();
            detail.actions.append(&chooser(&names, at, pick));
        }
        let install = gtk::Button::builder()
            .label("安裝")
            .css_classes(["suggested-action", "pill"])
            .build();
        install.connect_clicked(glib::clone!(
            #[weak]
            store,
            #[weak]
            detail,
            move |_| install_theme(&store, &detail)
        ));
        detail.actions.append(&install);
    }

    let place = theme
        .path
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let size = theme
        .files
        .get(detail.picked.get())
        .map(|file| file.size.clone())
        .unwrap_or_default();
    let facts: Vec<(&str, &str)> = if theme.id.is_empty() {
        vec![("位置", place.as_str())]
    } else {
        vec![
            ("作者", theme.author.as_str()),
            ("更新", theme.changed.as_str()),
            ("大小", size.as_str()),
            ("來源", "Pling"),
        ]
    };
    let facts: Vec<(&str, &str)> = facts.into_iter().filter(|(_, value)| !value.is_empty()).collect();
    detail.facts.append(&facts_line(&facts));
}

/// The cursors to try on, or the person's Dock in the icons; before an icon theme is
/// installed, Pling's picture of it.
fn show_hero(detail: &Rc<ThemeDetail>) {
    while let Some(child) = detail.hero.first_child() {
        detail.hero.remove(&child);
    }
    let round = detail.round.get() + 1;
    detail.round.set(round);
    let theme = detail.theme.borrow().clone();
    let at = detail.picked.get();
    match theme.look {
        Look::Cursors => show_cursors(detail, theme, at, round),
        Look::Icons => show_icons(detail, &theme, at),
    }
}

/// The pad of cursors to try on, from the pack picked, installed or fetched to the cache.
fn show_cursors(detail: &Rc<ThemeDetail>, theme: Theme, at: usize, round: u32) {
    detail.hero.append(&section("試用", ""));
    let pad = gtk::Box::builder()
        .homogeneous(true)
        .css_classes(["card"])
        .overflow(gtk::Overflow::Hidden)
        .build();
    pad.append(&loading());
    detail.hero.append(&pad);
    let folder = theme
        .folders
        .get(at.min(theme.folders.len().saturating_sub(1)))
        .cloned();
    background(
        move || {
            // Not installed, the pack is fetched to the cache to try it on.
            let path = match folder {
                Some(folder) => pling::folder_path(&folder).ok_or_else(|| format!("找不到 {folder}"))?,
                None => {
                    let file = theme.files.get(at).ok_or_else(String::new)?;
                    pling::fetch(&theme, file)?.remove(0)
                }
            };
            Ok((pling::shapes(&path, 48), pling::shapes(&path, 24)))
        },
        glib::clone!(
            #[weak]
            detail,
            #[weak]
            pad,
            move |found: Result<(pling::Shapes, pling::Shapes), String>| {
                if detail.round.get() != round {
                    return;
                }
                while let Some(child) = pad.first_child() {
                    pad.remove(&child);
                }
                let (big, small) = match found {
                    Ok(frames) => frames,
                    Err(err) => {
                        pad.append(&empty("dialog-warning-symbolic", "無法取得預覽", &err));
                        return;
                    }
                };
                while let Some(child) = detail.tile.first_child() {
                    detail.tile.remove(&child);
                }
                if let Some(arrow) = &big[0] {
                    let image = cursor_image(arrow, 40);
                    image.set_hexpand(true);
                    detail.tile.append(&image);
                }
                for (((label, _), big), small) in pling::SHAPES.iter().zip(big).zip(small) {
                    let zone = gtk::Box::builder()
                        .orientation(gtk::Orientation::Vertical)
                        .spacing(14)
                        .css_classes(["store-zone"])
                        .build();
                    let inner = gtk::Box::builder()
                        .orientation(gtk::Orientation::Vertical)
                        .spacing(14)
                        .valign(gtk::Align::Center)
                        .vexpand(true)
                        .build();
                    if let Some(big) = &big {
                        inner.append(&cursor_image(big, 30));
                    }
                    inner.append(
                        &gtk::Label::builder()
                            .label(*label)
                            .css_classes(["caption", "dim-label"])
                            .build(),
                    );
                    zone.append(&inner);
                    if let Some(small) = small {
                        zone.set_cursor(Some(&gdk::Cursor::from_texture(
                            &small.texture(),
                            small.xhot as i32,
                            small.yhot as i32,
                            None,
                        )));
                    }
                    pad.append(&zone);
                }
            }
        ),
    );
}

/// The person's Dock and folders drawn in the icon theme picked, or before it is
/// installed, Pling's picture of it.
fn show_icons(detail: &Rc<ThemeDetail>, theme: &Theme, at: usize) {
    let Some(folder) = theme
        .folders
        .get(at.min(theme.folders.len().saturating_sub(1)))
        .cloned()
    else {
        if let Some(url) = theme.previews.first() {
            let picture = web_picture(url, 320);
            picture.set_content_fit(gtk::ContentFit::Contain);
            picture.add_css_class("store-screenshot");
            detail.hero.append(&picture);
        }
        return;
    };
    let icons = icon_theme(&folder);
    while let Some(child) = detail.tile.first_child() {
        detail.tile.remove(&child);
    }
    if let Some(image) = themed(&icons, SAMPLE_ICONS[0], 72) {
        detail.tile.remove_css_class("store-tile");
        detail.tile.append(&image);
    }
    detail.hero.append(&section("你的 Dock", ""));
    let stage = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(22)
        .css_classes(["card"])
        .build();
    let dock = gtk::Box::builder()
        .spacing(10)
        .halign(gtk::Align::Center)
        .margin_top(28)
        .css_classes(["store-dock"])
        .build();
    stage.append(&dock);
    let folders = gtk::Box::builder()
        .spacing(28)
        .halign(gtk::Align::Center)
        .margin_bottom(22)
        .build();
    for (label, name) in FOLDERS {
        let figure = gtk::Box::new(gtk::Orientation::Vertical, 6);
        if let Some(image) = themed(&icons, &[name, "folder"], 44) {
            figure.append(&image);
        }
        figure.append(
            &gtk::Label::builder()
                .label(label)
                .css_classes(["caption"])
                .build(),
        );
        folders.append(&figure);
    }
    stage.append(&folders);
    detail.hero.append(&stage);
    background(pling::dock, move |apps: Vec<String>| {
        for app in apps {
            let info = gio::DesktopAppInfo::new(&format!("{app}.desktop"))
                .or_else(|| gio::DesktopAppInfo::new(&app));
            let names: Vec<String> = info
                .and_then(|info| info.icon())
                .and_then(|icon| icon.downcast::<gio::ThemedIcon>().ok())
                .map(|icon| icon.names().iter().map(ToString::to_string).collect())
                .unwrap_or_default();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            if let Some(image) = themed(&icons, &names, 44) {
                dock.append(&image);
            }
        }
    });
}

/// Says a change failed, with a way to try it again.
fn say_failed(store: &Rc<Store>, err: &str, retry: impl Fn() + 'static) {
    let toast = adw::Toast::builder()
        .title(err)
        .use_markup(false)
        .button_label("重試")
        .timeout(0)
        .build();
    toast.connect_button_clicked(move |_| retry());
    store.toasts.add_toast(toast);
}

fn install_theme(store: &Rc<Store>, detail: &Rc<ThemeDetail>) {
    let theme = detail.theme.borrow().clone();
    let Some(file) = theme.files.get(detail.picked.get()).cloned() else {
        return;
    };
    detail.busy.set(true);
    render_theme(store, detail);
    background(
        move || pling::install(&theme, &file),
        glib::clone!(
            #[weak]
            store,
            #[strong]
            detail,
            move |result: Result<Vec<String>, String>| {
                detail.busy.set(false);
                match result {
                    Ok(folders) => {
                        detail.theme.borrow_mut().folders = folders;
                        detail.picked.set(0);
                        show_hero(&detail);
                    }
                    Err(err) => say_failed(
                        &store,
                        &err,
                        glib::clone!(
                            #[weak]
                            store,
                            #[weak]
                            detail,
                            move || install_theme(&store, &detail)
                        ),
                    ),
                }
                render_theme(&store, &detail);
            }
        ),
    );
}

fn apply_theme(store: &Rc<Store>, detail: &Rc<ThemeDetail>, folder: String) {
    let look = detail.theme.borrow().look;
    background(
        {
            let folder = folder.clone();
            move || pling::apply(look, &folder)
        },
        glib::clone!(
            #[weak]
            store,
            #[weak]
            detail,
            move |result: Result<(), String>| {
                match result {
                    Ok(()) => *detail.using.borrow_mut() = folder,
                    Err(err) => say_failed(
                        &store,
                        &err,
                        glib::clone!(
                            #[weak]
                            store,
                            #[weak]
                            detail,
                            #[strong]
                            folder,
                            move || apply_theme(&store, &detail, folder.clone())
                        ),
                    ),
                }
                render_theme(&store, &detail);
            }
        ),
    );
}

fn remove_theme(store: &Rc<Store>, detail: &Rc<ThemeDetail>) {
    let name = detail.theme.borrow().name.clone();
    alert::confirm(
        &store.window,
        &format!("移除 {name}？"),
        None,
        "移除",
        glib::clone!(
            #[weak]
            store,
            #[weak]
            detail,
            move || {
                let theme = detail.theme.borrow().clone();
                background(
                    move || pling::remove(&theme),
                    glib::clone!(
                        #[weak]
                        store,
                        #[weak]
                        detail,
                        move |result: Result<(), String>| match result {
                            // Known only from this computer, there is nothing left to show.
                            Ok(()) if detail.theme.borrow().id.is_empty() => {
                                store.nav.pop();
                            }
                            Ok(()) => {
                                detail.theme.borrow_mut().folders.clear();
                                detail.picked.set(0);
                                render_theme(&store, &detail);
                                show_hero(&detail);
                            }
                            Err(err) => say_failed(
                                &store,
                                &err,
                                glib::clone!(
                                    #[weak]
                                    store,
                                    #[weak]
                                    detail,
                                    move || remove_theme(&store, &detail)
                                ),
                            ),
                        }
                    ),
                );
            }
        ),
    );
}

// Search.

fn search_page(store: &Rc<Store>, query: &str) -> adw::NavigationPage {
    let content = column();
    content.append(&loading());
    let query = query.to_string();
    let page = page(&format!("「{query}」的結果"), &content, None);
    background(
        move || {
            std::thread::scope(|scope| {
                let found = scope.spawn(|| pling::search(&query));
                (sources::search(&query), found.join().unwrap_or_default())
            })
        },
        glib::clone!(
            #[weak]
            store,
            #[weak]
            content,
            move |(apps, found): (Vec<App>, Vec<Theme>)| {
                while let Some(child) = content.first_child() {
                    content.remove(&child);
                }
                if apps.is_empty() && found.is_empty() {
                    content.append(&empty(
                        "system-search-symbolic",
                        "沒有結果",
                        "換個關鍵字，或檢查拼字。",
                    ));
                    return;
                }
                if !found.is_empty() {
                    let list = gtk::ListBox::builder()
                        .css_classes(["boxed-list"])
                        .selection_mode(gtk::SelectionMode::None)
                        .build();
                    let count = found.len();
                    for theme in found {
                        let row = adw::ActionRow::builder()
                            .title(glib::markup_escape_text(&theme.name))
                            .subtitle(glib::markup_escape_text(&theme.author))
                            .activatable(true)
                            .build();
                        row.add_suffix(&chip(theme.look.name(), false));
                        row.connect_activated(glib::clone!(
                            #[weak]
                            store,
                            move |_| store.nav.push(&theme_page(&store, theme.clone()))
                        ));
                        list.append(&row);
                    }
                    // After the apps, which are what a search is mostly for.
                    content.append(&section("主題", &format!("{count} 個")));
                    content.append(&list);
                }
                if apps.is_empty() {
                    return;
                }
                content.prepend(&app_list(
                    &store,
                    apps,
                    |app| {
                        if app.developer.is_empty() {
                            app.summary.clone()
                        } else {
                            format!("{} · {}", app.summary, app.developer)
                        }
                    },
                    |app| Some(chips_and_pill(app)),
                ));
            }
        ),
    );
    page
}

// Installed.

fn installed_page(store: &Rc<Store>) -> adw::NavigationPage {
    let content = column();
    content.append(&loading());
    let page = page("已安裝", &content, None);
    background(
        installed_with_icons,
        glib::clone!(
            #[weak]
            store,
            #[weak]
            content,
            move |found| {
                while let Some(child) = content.first_child() {
                    content.remove(&child);
                }
                // One table, where each is from in a column, rather than a list for each place.
                let mut apps: Vec<App> = found.into_values().flatten().collect();
                if apps.is_empty() {
                    content.append(&empty("system-software-install-symbolic", "沒有已安裝的軟體", ""));
                    return;
                }
                apps.sort_by_key(|app| app.name.to_lowercase());
                let tools: Vec<App> = apps.iter().filter(|app| app.cli).cloned().collect();
                let all = app_table(&store, apps.clone(), true).upcast::<gtk::Widget>();
                if tools.is_empty() {
                    content.append(&all);
                    return;
                }
                let tabs = gtk::Box::builder()
                    .css_classes(["linked"])
                    .halign(gtk::Align::Start)
                    .build();
                let all_tab = gtk::ToggleButton::builder()
                    .label(format!("全部　{}", apps.len()))
                    .active(true)
                    .build();
                let tools_tab = gtk::ToggleButton::builder()
                    .label(format!("指令列工具　{}", tools.len()))
                    .group(&all_tab)
                    .build();
                tabs.append(&all_tab);
                tabs.append(&tools_tab);
                content.append(&tabs);
                let tools = app_table(&store, tools, true).upcast::<gtk::Widget>();
                for (tab, view) in [(&all_tab, &all), (&tools_tab, &tools)] {
                    tab.bind_property("active", view, "visible").sync_create().build();
                    content.append(view);
                }
            }
        ),
    );
    page
}

/// What is installed, each app with the icon its desktop file names, as the Dock shows it.
fn installed_with_icons() -> std::collections::BTreeMap<u8, Vec<App>> {
    let mut found = sources::installed();
    for app in found.values_mut().flatten() {
        let Some(icon) = removal::launcher(app, &app.offers[0])
            .and_then(|info| info.downcast_ref::<gio::DesktopAppInfo>()?.string("Icon"))
        else {
            continue;
        };
        if Path::new(icon.as_str()).is_absolute() {
            app.icon = Some(PathBuf::from(icon.as_str()));
        } else {
            app.icon_name = icon.to_string();
        }
    }
    found
}

// One source.

fn source_page(store: &Rc<Store>, id: &'static str) -> adw::NavigationPage {
    let (title, _) = STANDARD
        .iter()
        .find(|(_, key)| *key == id)
        .copied()
        .unwrap_or(("", ""));
    let content = column();
    let facts: &[(&str, &str)] = match id {
        "flathub" => &[("權限", "按權限"), ("安裝到", "使用者")],
        "snap" => &[("權限", "受限"), ("更新", "自動")],
        "apt" => &[("權限", "需要管理員"), ("更新", "隨系統")],
        _ => &[("權限", "使用者層級"), ("更新", "手動")],
    };
    content.append(&facts_line(facts));
    content.append(&loading());
    let page = page(title, &content, None);
    let at = STANDARD.iter().position(|(_, key)| *key == id).unwrap_or(0) as u8;
    background(
        installed_with_icons,
        glib::clone!(
            #[weak]
            store,
            #[weak]
            content,
            move |mut found| {
                if let Some(last) = content.last_child() {
                    content.remove(&last);
                }
                let mut apps = found.remove(&at).unwrap_or_default();
                if at == 2 {
                    apps.retain(|app| app.offers[0].origin == sources::UBUNTU);
                }
                if apps.is_empty() {
                    content.append(&empty("system-software-install-symbolic", "沒有已安裝的軟體", ""));
                    return;
                }
                content.append(&section("已安裝", &format!("{} 個", apps.len())));
                content.append(&app_table(&store, apps, false));
            }
        ),
    );
    page
}

fn facts_line(facts: &[(&str, &str)]) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 24);
    for (name, value) in facts {
        let label = gtk::Label::builder()
            .use_markup(true)
            .label(format!(
                "<span alpha=\"70%\">{}</span> <b>{}</b>",
                glib::markup_escape_text(name),
                glib::markup_escape_text(value)
            ))
            .build();
        line.append(&label);
    }
    line
}

fn repository_page(store: &Rc<Store>, repo: Repository) -> adw::NavigationPage {
    let content = column();
    let host = repo
        .uri
        .split("://")
        .nth(1)
        .unwrap_or(&repo.uri)
        .trim_end_matches('/')
        .to_string();
    content.append(&facts_line(&[
        ("位址", &host),
        ("類型", "apt"),
        ("權限", "需要管理員"),
    ]));
    content.append(&loading());
    // Removing deletes the repository's file, so not one that names others too.
    let remove = gtk::Button::builder()
        .css_classes(["flat", "destructive-action"])
        .label("移除套件庫")
        .visible(sources::removable(&repo))
        .build();
    remove.connect_clicked(glib::clone!(
        #[weak]
        store,
        #[strong]
        repo,
        move |_| {
            let repo = repo.clone();
            alert::confirm(
                &store.window,
                &format!("移除 {} 套件庫？", repo.name),
                Some("已安裝的套件會留著，但不會再收到更新。"),
                "移除",
                glib::clone!(
                    #[weak]
                    store,
                    move || {
                        let plan = sources::remove_repository(&repo);
                        let reason = format!("移除 {} 套件庫", repo.name);
                        background(
                            move || sources::run(&plan, &reason),
                            glib::clone!(
                                #[weak]
                                store,
                                move |result: Result<(), String>| match result {
                                    Ok(()) => {
                                        fill_sidebar(&store);
                                        store.sidebar.select_row(store.sidebar.row_at_index(0).as_ref());
                                    }
                                    Err(err) if err.is_empty() => {}
                                    Err(err) => store.toasts.add_toast(
                                        adw::Toast::builder().title(err).use_markup(false).build()
                                    ),
                                }
                            ),
                        );
                    }
                ),
            );
        }
    ));
    let page = page(&repo.name, &content, Some(remove.upcast_ref()));
    background(
        move || sources::repository_packages(&repo),
        glib::clone!(
            #[weak]
            store,
            #[weak]
            content,
            move |apps: Vec<App>| {
                if let Some(last) = content.last_child() {
                    content.remove(&last);
                }
                if apps.is_empty() {
                    content.append(&empty("package-x-generic-symbolic", "沒有套件", ""));
                    return;
                }
                content.append(&section("套件", &format!("{} 個", apps.len())));
                content.append(&app_table(&store, apps, false));
            }
        ),
    );
    page
}

// Updates.

#[derive(Default)]
struct Updates {
    /// apt packages, with the versions they go from and to, and system Flatpaks.
    admin: Vec<(String, String, String)>,
    /// The person's own: Flatpaks and Homebrew.
    user: Vec<(String, String, String)>,
    snaps: Vec<String>,
    next_snap_refresh: String,
    /// Nekoland's own, when main has a newer commit than the one installed.
    nekoland: Option<selfupdate::Status>,
}

impl Updates {
    fn count(&self) -> usize {
        self.admin.len() + self.user.len() + self.snaps.len() + usize::from(self.nekoland.is_some())
    }
}

fn updates() -> Updates {
    let (apt, flatpaks, brew, (snaps, next), nekoland) = std::thread::scope(|scope| {
        let nekoland = scope.spawn(selfupdate::check);
        let apt = scope.spawn(sources::apt_updates);
        let flatpaks = scope.spawn(sources::flatpak_updates);
        let brew = scope.spawn(sources::brew_updates);
        let snaps = scope.spawn(sources::snap_updates);
        (
            apt.join().unwrap_or_default(),
            flatpaks.join().unwrap_or_default(),
            brew.join().unwrap_or_default(),
            snaps.join().unwrap_or_default(),
            nekoland
                .join()
                .ok()
                .and_then(Result::ok)
                .filter(|status| !status.is_current()),
        )
    });
    let system_flatpaks: Vec<String> =
        output_lines("flatpak", &["list", "--system", "--app", "--columns=application"]);
    let mut found = Updates {
        admin: apt
            .into_iter()
            .map(|(n, o, v)| (n, "apt".into(), format!("{o} → {v}")))
            .collect(),
        nekoland,
        ..Default::default()
    };
    for (id, _) in flatpaks {
        let entry = (id.clone(), "Flathub".into(), String::new());
        if system_flatpaks.contains(&id) {
            found.admin.push(entry);
        } else {
            found.user.push(entry);
        }
    }
    found
        .user
        .extend(brew.into_iter().map(|name| (name, "brew".into(), String::new())));
    found.snaps = snaps;
    found.next_snap_refresh = next;
    found
}

fn output_lines(program: &str, args: &[&str]) -> Vec<String> {
    std::process::Command::new(program)
        .args(args)
        .output()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn updates_page(store: &Rc<Store>) -> adw::NavigationPage {
    let content = column();
    content.append(&loading());
    let all = gtk::Button::builder()
        .css_classes(["suggested-action"])
        .label("全部更新")
        .sensitive(false)
        .build();
    let page = page("更新", &content, Some(all.upcast_ref()));
    background(
        updates,
        glib::clone!(
            #[weak]
            store,
            #[weak]
            content,
            #[weak]
            all,
            move |found: Updates| {
                while let Some(child) = content.first_child() {
                    content.remove(&child);
                }
                let count = found.count();
                store.updates_label.set_label(&if count > 0 {
                    count.to_string()
                } else {
                    String::new()
                });
                if count == 0 {
                    content.append(&empty("emblem-ok-symbolic", "沒有更新", "所有軟體都是最新版本。"));
                    return;
                }
                if let Some(status) = &found.nekoland {
                    let list = gtk::ListBox::builder()
                        .css_classes(["boxed-list"])
                        .selection_mode(gtk::SelectionMode::None)
                        .build();
                    list.append(&selfupdate::row(Some(status.clone())));
                    content.append(&list);
                }
                let band = |title: &str, end: String, items: &[(String, String, String)]| {
                    if items.is_empty() {
                        return;
                    }
                    content.append(&section(title, &end));
                    content.append(&package_list(items));
                };
                band("需要管理員", format!("{} 項", found.admin.len()), &found.admin);
                band("使用者層級", format!("{} 項", found.user.len()), &found.user);
                let snaps: Vec<_> = found
                    .snaps
                    .iter()
                    .map(|name| (name.clone(), "Snap".to_string(), String::new()))
                    .collect();
                band(
                    "自動",
                    if found.next_snap_refresh.is_empty() {
                        String::new()
                    } else {
                        format!("下次 {}", found.next_snap_refresh)
                    },
                    &snaps,
                );

                // Nekoland updates from its own row.
                all.set_sensitive(count > usize::from(found.nekoland.is_some()));
                let found = Rc::new(found);
                all.connect_clicked(glib::clone!(
                    #[weak]
                    store,
                    move |button| {
                        button.set_sensitive(false);
                        let plan = update_plan(&found);
                        background(
                            move || sources::run(&plan, "更新軟體"),
                            glib::clone!(
                                #[weak]
                                store,
                                move |result: Result<(), String>| {
                                    match &result {
                                        Err(err) if !err.is_empty() => store.toasts.add_toast(
                                            adw::Toast::builder()
                                                .title(err.as_str())
                                                .use_markup(false)
                                                .build(),
                                        ),
                                        _ => {}
                                    }
                                    store.nav.replace(&[updates_page(&store)]);
                                }
                            ),
                        );
                    }
                ));
            }
        ),
    );
    page
}

/// Packages, each its name over where it comes from, and at its end its versions.
fn package_list(items: &[(String, String, String)]) -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    for (name, from, versions) in items {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(name))
            .subtitle(glib::markup_escape_text(from))
            .build();
        if !versions.is_empty() {
            row.add_suffix(
                &gtk::Label::builder()
                    .label(versions)
                    .css_classes(["dim-label", "numeric"])
                    .build(),
            );
        }
        list.append(&row);
    }
    list
}

fn update_plan(found: &Updates) -> sources::Plan {
    let mut plan = sources::Plan::default();
    let apt: Vec<&str> = found
        .admin
        .iter()
        .filter(|(_, from, _)| from == "apt")
        .map(|(name, ..)| name.as_str())
        .collect();
    if !apt.is_empty() {
        let mut command: Vec<String> = sources::APT_GET
            .iter()
            .chain(&["install", "--only-upgrade"])
            .map(ToString::to_string)
            .collect();
        command.extend(apt.iter().map(ToString::to_string));
        plan.admin.push(command);
    }
    if found.admin.iter().any(|(_, from, _)| from == "Flathub") {
        plan.admin.push(
            ["flatpak", "update", "--system", "-y", "--noninteractive"]
                .map(String::from)
                .to_vec(),
        );
    }
    // The person's own go after the administrator's, so a failing brew does not hold back
    // the system's updates.
    if found.user.iter().any(|(_, from, _)| from == "Flathub") {
        plan.after.push(
            ["flatpak", "update", "--user", "-y", "--noninteractive"]
                .map(String::from)
                .to_vec(),
        );
    }
    if found.user.iter().any(|(_, from, _)| from == "brew") {
        plan.after.push(["brew", "upgrade"].map(String::from).to_vec());
    }
    if !found.snaps.is_empty() {
        plan.admin.push(["snap", "refresh"].map(String::from).to_vec());
    }
    plan
}

// An app's page.

struct Detail {
    app: RefCell<App>,
    /// The offer the header's button installs, by its index in the app's offers.
    picked: RefCell<usize>,
    busy: RefCell<bool>,
    /// How far the change running, if one is, has got.
    watch: RefCell<Option<sources::Watch>>,
    actions: gtk::Box,
    table: gtk::Box,
    command: gtk::Box,
}

/// The top of an app's page: its icon, name and summary, and a box for its buttons, which is
/// returned with it.
fn app_head(app: &App) -> (gtk::Box, gtk::Box) {
    let head = gtk::Box::builder()
        .spacing(18)
        .margin_top(8)
        .margin_bottom(8)
        .build();
    head.append(&icon(app, 96));
    let names = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .spacing(2)
        .build();
    let name = gtk::Label::builder()
        .label(&app.name)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["store-name"])
        .build();
    if app.cli {
        name.add_css_class("store-mono");
    }
    names.append(&name);
    let byline = [app.summary.as_str(), app.developer.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    names.append(
        &gtk::Label::builder()
            .label(&byline)
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label"])
            .build(),
    );
    head.append(&names);
    let actions = gtk::Box::builder().spacing(8).valign(gtk::Align::Center).build();
    head.append(&actions);
    (head, actions)
}

fn description_label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .halign(gtk::Align::Start)
        .wrap(true)
        .max_width_chars(80)
        .lines(8)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label"])
        .build()
}

fn detail_page(store: &Rc<Store>, app: App) -> adw::NavigationPage {
    detail_view(store, app).0
}

/// An app's page, and what it shows, for what asks of it as its buttons do.
fn detail_view(store: &Rc<Store>, app: App) -> (adw::NavigationPage, Rc<Detail>) {
    let content = column();
    let (head, actions) = app_head(&app);
    content.append(&head);

    let command = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&command);
    if !app.cli && !app.screenshot.is_empty() {
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .height_request(320)
            .css_classes(["store-screenshot"])
            .build();
        content.append(&picture);
        let url = app.screenshot.clone();
        background(
            move || sources::fetch(&url),
            glib::clone!(
                #[weak]
                picture,
                move |bytes: Option<Vec<u8>>| match bytes
                    .and_then(|bytes| gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)).ok())
                {
                    Some(texture) => picture.set_paintable(Some(&texture)),
                    None => picture.set_visible(false),
                }
            ),
        );
    }
    if let Some(facts) = if app.cli { cli_facts(&app) } else { app_facts(&app) } {
        content.append(&facts);
    }
    if !app.description.is_empty() {
        content.append(&description_label(&app.description));
    }
    let table = gtk::Box::new(gtk::Orientation::Vertical, 10);
    content.append(&table);

    let picked = app.installed().map_or(0, |installed| {
        app.offers
            .iter()
            .position(|o| std::ptr::eq(o, installed))
            .unwrap_or(0)
    });
    let detail = Rc::new(Detail {
        app: RefCell::new(app),
        picked: RefCell::new(picked),
        busy: RefCell::new(false),
        watch: RefCell::default(),
        actions,
        table,
        command,
    });
    render(store, &detail);
    let title = detail.app.borrow().name.clone();
    let page = page(&title, &content, None);
    // The page's buttons hold the detail weakly; the page holds it for as long as it is shown,
    // and lets go when it is popped and disposed.
    page.connect_destroy(glib::clone!(
        #[strong]
        detail,
        move |_| drop(detail.busy.borrow())
    ));

    // Other places that have it: a search by its name finds them, kept if they are it.
    let current = detail.app.borrow().clone();
    background(
        move || {
            let query = if current.cli {
                current.key.clone()
            } else {
                current.name.clone()
            };
            let found = sources::search(&query)
                .into_iter()
                .find(|found| found.key == current.key);
            // Sizes are filled after merging, since merging keeps only one of two equal offers.
            let mut merged = sources::merge([Some(current), found].into_iter().flatten()).remove(0);
            sources::fill_sizes(&mut merged);
            merged
        },
        glib::clone!(
            #[weak]
            store,
            #[strong]
            detail,
            move |merged: App| {
                // The installed offer keeps what this page knew of it.
                *detail.picked.borrow_mut() = merged
                    .installed()
                    .and_then(|i| merged.offers.iter().position(|o| std::ptr::eq(o, i)))
                    .unwrap_or(0);
                *detail.app.borrow_mut() = merged;
                if !*detail.busy.borrow() {
                    render(&store, &detail);
                }
            }
        ),
    );
    (page, detail)
}

/// Opens the page of the installed app whose desktop file `desktop_id` is, and asks to remove it.
fn remove_launcher(store: &Rc<Store>, desktop_id: String) {
    let wanted = desktop_id.clone();
    background(
        move || {
            installed_with_icons().into_values().flatten().find_map(|app| {
                let offer = app.installed()?.clone();
                let id = removal::launcher(&app, &offer)?.id()?;
                (id == wanted).then_some((app, offer))
            })
        },
        glib::clone!(
            #[weak]
            store,
            move |found: Option<(App, Offer)>| match found {
                Some((app, offer)) => {
                    let (page, detail) = detail_view(&store, app);
                    store.nav.push(&page);
                    confirm_remove(&store, &detail, &offer);
                }
                None => {
                    let name = gio::DesktopAppInfo::new(&desktop_id)
                        .map_or_else(|| desktop_id.clone(), |info| info.display_name().to_string());
                    let title = format!("無法移除 {name}");
                    alert::notice(&store.window, &title, Some("找不到安裝它的套件"));
                }
            }
        ),
    );
}

/// What a graphical app's page shows in a row under its head; the rest is per place, in the table.
fn app_facts(app: &App) -> Option<gtk::Widget> {
    let mut facts: Vec<(&str, String)> = Vec::new();
    if !app.developer.is_empty() {
        facts.push(("開發者", app.developer.clone()));
    }
    if !app.license.is_empty() {
        facts.push(("授權", app.license.clone()));
    }
    if !app.homepage.is_empty() {
        facts.push(("首頁", bare_address(&app.homepage)));
    }
    fact_grid(facts)
}

fn cli_facts(app: &App) -> Option<gtk::Widget> {
    let offer = app
        .offers
        .iter()
        .find(|o| o.kind == Some(Kind::Brew))
        .or_else(|| app.offers.first());
    let mut facts: Vec<(&str, String)> = Vec::new();
    if let Some(offer) = offer.filter(|o| o.kind == Some(Kind::Brew)) {
        facts.push((
            "Tap",
            if offer.via == "brew" {
                "homebrew/core".into()
            } else {
                offer.via.clone()
            },
        ));
        facts.push((
            "類型",
            if offer.cask {
                "cask".into()
            } else {
                "formula".into()
            },
        ));
    }
    if !app.license.is_empty() {
        facts.push(("授權", app.license.clone()));
    }
    if !app.homepage.is_empty() {
        facts.push(("首頁", bare_address(&app.homepage)));
    }
    fact_grid(facts)
}

/// A web address as the facts show it, without its scheme or a trailing slash.
fn bare_address(url: &str) -> String {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string()
}

/// Facts side by side on a card, each its name over its value; None for no facts.
fn fact_grid(facts: Vec<(&str, String)>) -> Option<gtk::Widget> {
    if facts.is_empty() {
        return None;
    }
    let grid = gtk::Box::builder()
        .css_classes(["store-facts"])
        .homogeneous(true)
        .build();
    for (name, value) in facts {
        // Their padding is the stylesheet's, so the first can sit flush with the page.
        let cell = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .build();
        cell.append(
            &gtk::Label::builder()
                .label(name)
                .xalign(0.0)
                .css_classes(["store-fact-label"])
                .build(),
        );
        cell.append(
            &gtk::Label::builder()
                .label(&value)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .selectable(true)
                .build(),
        );
        grid.append(&cell);
    }
    Some(grid.upcast())
}

/// Draws the header's buttons, the command an installed command-line program gives, and
/// the source table, from the app as it now is.
fn render(store: &Rc<Store>, detail: &Rc<Detail>) {
    for holder in [&detail.actions, &detail.table, &detail.command] {
        while let Some(child) = holder.first_child() {
            holder.remove(&child);
        }
    }
    let app = detail.app.borrow();
    if app.offers.is_empty() {
        return;
    }
    let picked = (*detail.picked.borrow()).min(app.offers.len() - 1);
    let installed = app.installed().cloned();
    let busy = *detail.busy.borrow();

    render_actions(store, detail, &app, picked, installed.as_ref(), busy);

    // What an installed command-line program is run as.
    if app.cli {
        if let Some(installed) = installed.clone().filter(|_| !busy) {
            show_command(detail, installed);
        }
    }

    render_sources(store, detail, &app, picked, installed.as_ref(), busy);
}

/// The header's buttons: the work going on, the way to remove what is installed, or the
/// place to install from with the button that does.
fn render_actions(
    store: &Rc<Store>,
    detail: &Rc<Detail>,
    app: &App,
    picked: usize,
    installed: Option<&Offer>,
    busy: bool,
) {
    if busy {
        detail.actions.append(&working(detail.watch.borrow().clone()));
    } else if let Some(installed) = installed {
        detail.actions.append(
            &gtk::Label::builder()
                .label(format!("來自 {}", installed.origin))
                .css_classes(["dim-label"])
                .build(),
        );
        let remove = gtk::Button::builder().css_classes(["flat"]).label("移除").build();
        let offer = installed.clone();
        remove.connect_clicked(glib::clone!(
            #[weak]
            store,
            #[weak]
            detail,
            move |_| confirm_remove(&store, &detail, &offer)
        ));
        detail.actions.append(&remove);
        if !app.cli {
            if let Some(info) = removal::launcher(app, installed) {
                detail.actions.append(&open_button(info));
            }
        }
    } else {
        let offer = &app.offers[picked];
        if app.offers.len() > 1 {
            let origins: Vec<String> = app.offers.iter().map(|o| o.origin.clone()).collect();
            detail.actions.append(&chooser(
                &origins,
                picked,
                glib::clone!(
                    #[weak]
                    store,
                    #[weak]
                    detail,
                    move |at| {
                        *detail.picked.borrow_mut() = at;
                        render(&store, &detail);
                    }
                ),
            ));
        }
        let install = gtk::Button::builder()
            .css_classes(["suggested-action", "pill"])
            .build();
        install.set_child(Some(&button_content(offer.admin, "安裝")));
        install.connect_clicked(glib::clone!(
            #[weak]
            store,
            #[weak]
            detail,
            move |_| {
                let offer = detail.app.borrow().offers[*detail.picked.borrow()].clone();
                start_install(&store, &detail, offer, None);
            }
        ));
        detail.actions.append(&install);
    }
}

/// The command an installed command-line program is run as, with a button to copy it.
fn show_command(detail: &Rc<Detail>, installed: Offer) {
    let holder = detail.command.clone();
    background(
        move || sources::commands(&installed),
        move |commands: Vec<String>| {
            if commands.is_empty() {
                return;
            }
            let line = gtk::Box::builder().spacing(12).css_classes(["card"]).build();
            let text = gtk::Label::builder()
                .label(format!("$ {}", commands.join("  ")))
                .xalign(0.0)
                .hexpand(true)
                .selectable(true)
                .margin_start(16)
                .margin_top(14)
                .margin_bottom(14)
                .css_classes(["store-command"])
                .build();
            line.append(&text);
            let copy = gtk::Button::builder()
                .label("拷貝")
                .valign(gtk::Align::Center)
                .margin_end(8)
                .build();
            let first = commands[0].clone();
            copy.connect_clicked(move |button| button.clipboard().set_text(&first));
            line.append(&copy);
            holder.append(&line);
        },
    );
}

/// The source table: one row each place, its facts in columns.
fn render_sources(
    store: &Rc<Store>,
    detail: &Rc<Detail>,
    app: &App,
    picked: usize,
    installed: Option<&Offer>,
    busy: bool,
) {
    detail
        .table
        .append(&section("安裝來源", &format!("{} 個", app.offers.len())));
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    // Radios show which place 安裝 uses; the row, not the radio, picks it.
    let mut first: Option<gtk::CheckButton> = None;
    for (at, offer) in app.offers.iter().enumerate() {
        // One place has nothing to choose, and a lone radio would draw as a check box.
        let lead: gtk::Widget = if installed.is_some() || app.offers.len() == 1 {
            let mark = gtk::Image::builder()
                .pixel_size(16)
                .valign(gtk::Align::Start)
                .build();
            if offer.installed.is_some() {
                mark.set_icon_name(Some("object-select-symbolic"));
            }
            mark.set_visible(app.offers.len() > 1);
            mark.upcast()
        } else {
            let radio = gtk::CheckButton::builder()
                .active(at == picked)
                .can_target(false)
                .can_focus(false)
                .sensitive(!busy)
                .valign(gtk::Align::Start)
                .build();
            radio.set_group(first.as_ref());
            first.get_or_insert_with(|| radio.clone());
            radio.upcast()
        };
        let line = source_line(offer, &lead);
        line.append(&row_end(
            store,
            detail,
            offer,
            at,
            installed,
            busy && at == picked,
        ));
        let row = gtk::ListBoxRow::builder()
            .activatable(installed.is_none() && !busy)
            .child(&line)
            .css_classes(["store-source"])
            .build();
        if installed.is_none() && at == picked {
            row.add_css_class("picked");
        }
        list.append(&row);
    }
    list.connect_row_activated(glib::clone!(
        #[weak]
        store,
        #[weak]
        detail,
        move |_, row| {
            if *detail.busy.borrow() || detail.app.borrow().installed().is_some() {
                return;
            }
            *detail.picked.borrow_mut() = row.index() as usize;
            render(&store, &detail);
        }
    ));
    detail.table.append(&list);
}

/// A row of the source list up to its button: `lead` (its radio or mark), the place, its
/// version, size and publisher, and how it updates and is confined as chips.
fn source_line(offer: &Offer, lead: &gtk::Widget) -> gtk::Box {
    let line = gtk::Box::builder()
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(CARD_PAD)
        .margin_end(CARD_PAD)
        .build();
    line.append(lead);
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(3)
        .hexpand(true)
        .build();
    let place = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    place.append(
        &gtk::Label::builder()
            .label(&offer.origin)
            .css_classes(["heading"])
            .build(),
    );
    place.append(
        &gtk::Label::builder()
            .label(&offer.via)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    text.append(&place);
    let version = offer.installed.clone().unwrap_or_else(|| offer.version.clone());
    let facts = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    facts.append(
        &gtk::Label::builder()
            .label(
                [or_dash(&version), offer.size.clone(), offer.publisher.clone()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("　·　"),
            )
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label", "numeric"])
            .build(),
    );
    if offer.verified {
        facts.append(&gtk::Image::from_icon_name("object-select-symbolic"));
    }
    text.append(&facts);
    let marks = gtk::Box::builder().spacing(4).margin_top(3).build();
    marks.append(&chip(&format!("更新 {}", offer.updates()), false));
    marks.append(&chip(&format!("隔離 {}", offer.sandbox()), false));
    if offer.admin {
        marks.append(&chip("需要管理員", false));
    }
    text.append(&marks);
    line.append(&text);
    line
}

fn open_button(info: gio::AppInfo) -> gtk::Button {
    let open = gtk::Button::builder()
        .label("打開")
        .css_classes(["suggested-action", "pill"])
        .build();
    open.connect_clicked(move |_| {
        if info.downcast_ref::<gio::DesktopAppInfo>().is_some_and(|entry| {
            entry.has_key("X-Flatpak") && entry.id().is_some_and(|id| ipc::launch_flatpak(&id))
        }) {
            return;
        }
        if let Err(err) = info.launch(&[], gio::AppLaunchContext::NONE) {
            eprintln!("open: {err}");
        }
    });
    open
}

fn or_dash(value: &str) -> String {
    if value.is_empty() {
        "—".into()
    } else {
        value.to_string()
    }
}

/// What a page's main button becomes while it works.
fn working(watch: Option<sources::Watch>) -> gtk::Widget {
    let bar = gtk::ProgressBar::builder()
        .width_request(120)
        .valign(gtk::Align::Center)
        .build();
    follow_progress(&bar, watch);
    bar.upcast()
}

/// How often a working bar moves, or looks at how far its change has got.
const PROGRESS_TICK: std::time::Duration = std::time::Duration::from_millis(120);

/// Keeps `bar` at how far the change `watch` follows has got, going back and forth until it
/// says (while the password is asked, say) or where nothing tells.
fn follow_progress(bar: &gtk::ProgressBar, watch: Option<sources::Watch>) {
    glib::timeout_add_local(
        PROGRESS_TICK,
        glib::clone!(
            #[weak]
            bar,
            #[upgrade_or]
            glib::ControlFlow::Break,
            move || {
                let progress = watch.as_ref().and_then(|watch| *watch.lock().ok()?);
                match progress {
                    Some(progress) => {
                        let stage = if progress.downloading {
                            "下載中"
                        } else {
                            "安裝中"
                        };
                        bar.set_fraction(progress.fraction);
                        bar.set_text(Some(&format!("{stage} {:.0}%", progress.fraction * 100.0)));
                        bar.set_show_text(true);
                    }
                    None => bar.pulse(),
                }
                glib::ControlFlow::Continue
            }
        ),
    );
}

/// A button showing the one of `labels` at `at`, whose menu picks another.
fn chooser(labels: &[String], at: usize, pick: impl Fn(usize) + 'static) -> gtk::MenuButton {
    let menu = gio::Menu::new();
    for (at, label) in labels.iter().enumerate() {
        menu.append(Some(label), Some(&format!("detail.pick({at})")));
    }
    let button = gtk::MenuButton::builder()
        .label(&labels[at])
        .menu_model(&menu)
        .css_classes(["flat"])
        .build();
    let group = gio::SimpleActionGroup::new();
    let action = gio::SimpleAction::new("pick", Some(glib::VariantTy::INT32));
    action.connect_activate(move |_, at| {
        if let Some(at) = at.and_then(glib::Variant::get::<i32>) {
            pick(at as usize);
        }
    });
    group.add_action(&action);
    button.insert_action_group("detail", Some(&group));
    button
}

fn button_content(admin: bool, label: &str) -> gtk::Widget {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    if admin {
        line.append(&gtk::Image::from_icon_name("system-lock-screen-symbolic"));
    }
    line.append(&gtk::Label::new(Some(label)));
    line.set_halign(gtk::Align::Center);
    line.upcast()
}

/// What the right end of a source row holds: a spinner while installing there, 已安裝,
/// 改用 on the others once one is installed, or 未加入 for a repository not yet added.
fn row_end(
    store: &Rc<Store>,
    detail: &Rc<Detail>,
    offer: &Offer,
    _at: usize,
    installed: Option<&Offer>,
    working: bool,
) -> gtk::Widget {
    let end = gtk::Box::builder()
        .width_request(88)
        .halign(gtk::Align::End)
        .build();
    if working {
        end.append(
            &gtk::Spinner::builder()
                .spinning(true)
                .halign(gtk::Align::End)
                .hexpand(true)
                .build(),
        );
    } else if offer.installed.is_some() {
        end.append(
            &gtk::Label::builder()
                .label("已安裝")
                .hexpand(true)
                .xalign(1.0)
                .css_classes(["dim-label", "caption"])
                .build(),
        );
    } else if let Some(installed) = installed {
        let button = gtk::Button::builder()
            .css_classes(["small", "pill"])
            .halign(gtk::Align::End)
            .hexpand(true)
            .build();
        button.set_child(Some(&button_content(offer.admin || installed.admin, "改用")));
        let (to, from) = (offer.clone(), installed.clone());
        button.connect_clicked(glib::clone!(
            #[weak]
            store,
            #[weak]
            detail,
            move |_| confirm_switch(&store, &detail, to.clone(), from.clone())
        ));
        end.append(&button);
    } else if offer.repo.is_some() {
        end.append(
            &gtk::Label::builder()
                .label("未加入")
                .hexpand(true)
                .xalign(1.0)
                .css_classes(["dim-label", "caption"])
                .build(),
        );
    }
    end.upcast()
}

fn start_install(store: &Rc<Store>, detail: &Rc<Detail>, offer: Offer, replacing: Option<Offer>) {
    let Some(vendor) = offer.repo else {
        install(store, detail, offer, replacing);
        return;
    };
    confirm_repository(
        &store.window,
        vendor,
        glib::clone!(
            #[weak]
            store,
            #[weak]
            detail,
            move || install(&store, &detail, offer.clone(), replacing.clone())
        ),
    );
}

/// Asks before adding a vendor's repository, which can then install or update any package;
/// `then` installs with it.
fn confirm_repository(parent: &impl IsA<gtk::Widget>, vendor: &sources::Vendor, then: impl Fn() + 'static) {
    let dialog = adw::AlertDialog::new(
        Some(&format!("加入 {} 的套件庫？", vendor.name)),
        Some(&format!(
            "{}\n加入後，{} 可以隨系統更新安裝或更新任何套件。",
            vendor.uri, vendor.name
        )),
    );
    dialog.add_responses(&[("cancel", "取消"), ("add", "加入")]);
    dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);
    dialog.connect_response(Some("add"), move |_, _| then());
    dialog.present(Some(parent));
}

fn confirm_switch(store: &Rc<Store>, detail: &Rc<Detail>, to: Offer, from: Offer) {
    let dialog = adw::AlertDialog::new(
        Some(&format!("改用 {}？", to.origin)),
        Some(&format!("裝好後會移除 {} 的版本。設定不會帶過去。", from.origin)),
    );
    dialog.add_responses(&[("cancel", "取消"), ("switch", "改用")]);
    dialog.set_response_appearance("switch", adw::ResponseAppearance::Suggested);
    dialog.connect_response(
        Some("switch"),
        glib::clone!(
            #[weak]
            store,
            #[weak]
            detail,
            move |_, _| start_install(&store, &detail, to.clone(), Some(from.clone()))
        ),
    );
    dialog.present(Some(&store.window));
}

fn confirm_remove(store: &Rc<Store>, detail: &Rc<Detail>, offer: &Offer) {
    let app = detail.app.borrow().clone();
    let (id, name) = (offer.id.clone(), app.name.clone());
    removal::confirm(
        &store.window,
        &app,
        offer,
        glib::clone!(
            #[weak]
            store,
            #[weak]
            detail,
            move |plan, leftovers| {
                let window = store.window.clone();
                change(
                    &store,
                    &detail,
                    plan,
                    format!("移除 {name}"),
                    Rc::new(move |app: &mut App| {
                        for o in &mut app.offers {
                            if o.id == id {
                                o.installed = None;
                            }
                        }
                        removal::trash_leftovers(&window, &leftovers);
                    }),
                );
            }
        ),
    );
}

/// Installs an offer; switching, the one it replaces is removed only once the new one is
/// in, so that a failed install leaves the old one as it was.
fn install(store: &Rc<Store>, detail: &Rc<Detail>, offer: Offer, replacing: Option<Offer>) {
    let name = detail.app.borrow().name.clone();
    let mut plan = sources::install_plan(&offer);
    if let Some(old) = &replacing {
        // The administrator's part of the removal follows the install's in the same sudo;
        // the person's own waits for both, so that a password not given keeps the old one.
        let remove = sources::remove_plan(old, false);
        plan.admin.extend(remove.admin);
        plan.after.extend(remove.user);
    }
    let browser = browsers::is_browser(&offer).then(|| offer.clone());
    let (id, origin, old_id) = (offer.id.clone(), offer.origin, replacing.map(|o| o.id));
    change(
        store,
        detail,
        plan,
        format!("安裝 {name}"),
        Rc::new(move |app: &mut App| {
            if let Some(offer) = &browser {
                default_browser_if_none(offer.clone());
            }
            for o in &mut app.offers {
                if o.id == id && o.origin == origin {
                    o.installed = Some(o.version.clone());
                    o.repo = None;
                } else if Some(&o.id) == old_id.as_ref() {
                    o.installed = None;
                }
            }
        }),
    );
}

/// The first browser installed opens links, as there was nothing else to open them.
fn default_browser_if_none(offer: Offer) {
    if web::default().is_some() {
        return;
    }
    web::when_listed(
        move || browsers::entry_of(&offer),
        |found| match found {
            Some(app) => web::make_default(&app),
            None => eprintln!("store: the installed browser's desktop entry did not appear"),
        },
    );
}

/// Runs a change in the background, the page showing it working, and on success updates
/// what the page knows; a failure is said in a toast with a way to try again.
fn change(
    store: &Rc<Store>,
    detail: &Rc<Detail>,
    plan: sources::Plan,
    reason: String,
    done: Rc<dyn Fn(&mut App)>,
) {
    let watch = sources::Watch::default();
    *detail.busy.borrow_mut() = true;
    *detail.watch.borrow_mut() = Some(watch.clone());
    render(store, detail);
    let plan = Rc::new(plan);
    let job = {
        let plan = sources::Plan::clone(&plan);
        let reason = reason.clone();
        move || sources::run_watched(&plan, &reason, &watch)
    };
    background(
        job,
        glib::clone!(
            #[weak]
            store,
            #[strong]
            detail,
            move |result: Result<(), String>| {
                *detail.busy.borrow_mut() = false;
                *detail.watch.borrow_mut() = None;
                match result {
                    Ok(()) => {
                        done(&mut detail.app.borrow_mut());
                        count_updates(&store);
                    }
                    // Asked for the password and cancelled: back as it was, with nothing to say.
                    Err(err) if err.is_empty() => {}
                    Err(err) => say_failed(
                        &store,
                        &err,
                        glib::clone!(
                            #[weak]
                            store,
                            #[strong]
                            detail,
                            #[strong]
                            plan,
                            #[strong]
                            reason,
                            #[strong]
                            done,
                            move || {
                                let plan = sources::Plan::clone(&plan);
                                change(&store, &detail, plan, reason.clone(), done.clone());
                            }
                        ),
                    ),
                }
                render(&store, &detail);
            }
        ),
    );
}

// A package file.

struct DebPage {
    path: PathBuf,
    busy: Cell<bool>,
    /// How far the install running, if one is, has got.
    watch: RefCell<Option<sources::Watch>>,
    /// What the file is once read, or why it could not be read.
    found: RefCell<Option<Result<deb::Inspection, String>>>,
    content: gtk::Box,
    page: glib::WeakRef<adw::NavigationPage>,
}

fn deb_page(store: &Rc<Store>, path: PathBuf) -> adw::NavigationPage {
    let content = column();
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let page = page(&file_name, &content, None);
    let deb = Rc::new(DebPage {
        path,
        busy: Cell::new(false),
        watch: RefCell::default(),
        found: RefCell::default(),
        content,
        page: page.downgrade(),
    });
    // As an app's page does, the page holds what it shows until it is popped and disposed.
    page.connect_destroy(glib::clone!(
        #[strong]
        deb,
        move |_| {
            let _ = &deb;
        }
    ));
    render_deb(store, &deb);
    read_deb(store, &deb);
    page
}

/// Reads the file and asks about it, as again once it is installed, and shows what it is.
fn read_deb(store: &Rc<Store>, deb: &Rc<DebPage>) {
    let path = deb.path.clone();
    background(
        move || deb::inspect(&path),
        glib::clone!(
            #[weak]
            store,
            #[weak]
            deb,
            move |found: Result<deb::Inspection, String>| {
                deb.busy.set(false);
                *deb.found.borrow_mut() = Some(found);
                render_deb(&store, &deb);
            }
        ),
    );
}

fn render_deb(store: &Rc<Store>, deb: &Rc<DebPage>) {
    while let Some(child) = deb.content.first_child() {
        deb.content.remove(&child);
    }
    let found = deb.found.borrow();
    let found = match found.as_ref() {
        None => {
            deb.content.append(&loading());
            return;
        }
        Some(Err(err)) => {
            deb.content
                .append(&empty("dialog-warning-symbolic", "無法讀取這個套件檔", err));
            return;
        }
        Some(Ok(found)) => found,
    };
    let package = &found.package;
    if let Some(page) = deb.page.upgrade() {
        page.set_title(&package.name);
    }
    let launcher = deb_launcher(&found.entries);
    let app = App {
        name: package.name.clone(),
        summary: package.summary.clone(),
        developer: package.maintainer.clone(),
        icon_name: launcher.as_ref().map(themed_icon_name).unwrap_or_default(),
        ..Default::default()
    };
    let (head, actions) = app_head(&app);
    deb.content.append(&head);
    deb_actions(store, deb, found, launcher, &actions);
    let facts: Vec<(&str, String)> = [
        ("版本", package.version.clone()),
        ("大小", package.size(found.file_bytes)),
        ("架構", package.architecture.clone()),
        ("首頁", bare_address(&package.homepage)),
    ]
    .into_iter()
    .filter(|(_, value)| !value.is_empty())
    .collect();
    if let Some(grid) = fact_grid(facts) {
        deb.content.append(&grid);
    }
    if !package.description.is_empty() {
        deb.content.append(&description_label(&package.description));
    }
    match &found.changes {
        Ok(changes) => {
            let installs: Vec<(String, String, String)> = changes
                .installs
                .iter()
                .map(|change| {
                    let versions = match &change.from {
                        Some(from) => format!("{from} → {}", change.version),
                        None => change.version.clone(),
                    };
                    (change.name.clone(), String::new(), versions)
                })
                .collect();
            let removes: Vec<(String, String, String)> = changes
                .removes
                .iter()
                .map(|name| (name.clone(), String::new(), String::new()))
                .collect();
            for (title, items) in [("一併安裝", installs), ("一併移除", removes)] {
                if items.is_empty() {
                    continue;
                }
                deb.content
                    .append(&section(title, &format!("{} 個", items.len())));
                deb.content.append(&package_list(&items));
            }
        }
        Err(err) => {
            deb.content.append(&section("相依套件", ""));
            deb.content.append(
                &gtk::Label::builder()
                    .label(err)
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["dim-label"])
                    .build(),
            );
        }
    }
}

/// The first program the installed package lists, to open it with.
fn deb_launcher(entries: &[PathBuf]) -> Option<gio::AppInfo> {
    entries
        .iter()
        .find_map(|path| gio::DesktopAppInfo::from_filename(path).filter(AppInfoExt::should_show))
        .map(Cast::upcast)
}

fn themed_icon_name(info: &gio::AppInfo) -> String {
    info.icon()
        .and_then(|icon| icon.downcast::<gio::ThemedIcon>().ok())
        .and_then(|icon| icon.names().first().map(ToString::to_string))
        .unwrap_or_default()
}

/// The header's buttons: how the file stands to what is installed, and the install, which
/// is withheld where apt says it cannot be done.
fn deb_actions(
    store: &Rc<Store>,
    deb: &Rc<DebPage>,
    found: &deb::Inspection,
    launcher: Option<gio::AppInfo>,
    actions: &gtk::Box,
) {
    let state = |text: &str| {
        gtk::Label::builder()
            .label(text)
            .css_classes(["dim-label"])
            .build()
    };
    if deb.busy.get() {
        actions.append(&working(deb.watch.borrow().clone()));
        return;
    }
    if !found.fits {
        actions.append(&state(&format!("不支援 {} 架構", found.package.architecture)));
        return;
    }
    let standing = found.standing();
    let (said, verb) = match &standing {
        deb::Standing::New => (None, "安裝"),
        deb::Standing::Upgrade(from) => (Some(format!("已安裝較舊的 {from}")), "更新"),
        deb::Standing::Same => (Some("已安裝此版本".to_string()), "重新安裝"),
        deb::Standing::Downgrade(from) => (Some(format!("已安裝較新的 {from}")), "降級"),
    };
    if let Some(said) = said {
        actions.append(&state(&said));
    }
    let launcher = launcher.filter(|_| standing == deb::Standing::Same);
    let install = gtk::Button::builder().sensitive(found.changes.is_ok()).build();
    install.set_child(Some(&button_content(true, verb)));
    // Installed as it is, opening it is what is mostly wanted.
    let classes: &[&str] = if launcher.is_some() {
        &["flat"]
    } else {
        &["suggested-action", "pill"]
    };
    for class in classes {
        install.add_css_class(class);
    }
    install.connect_clicked(glib::clone!(
        #[weak]
        store,
        #[weak]
        deb,
        move |_| start_deb_install(&store, &deb)
    ));
    actions.append(&install);
    if let Some(info) = launcher {
        actions.append(&open_button(info));
    }
}

/// Installs the file, asking first when it would put an older version in place of a newer.
fn start_deb_install(store: &Rc<Store>, deb: &Rc<DebPage>) {
    let (name, version, standing) = match deb.found.borrow().as_ref() {
        Some(Ok(found)) => (
            found.package.name.clone(),
            found.package.version.clone(),
            found.standing(),
        ),
        _ => return,
    };
    if !matches!(standing, deb::Standing::Downgrade(_)) {
        install_deb(store, deb, &name, &standing);
        return;
    }
    alert::confirm(
        &store.window,
        &format!("將 {name} 降級到 {version}？"),
        None,
        "降級",
        glib::clone!(
            #[weak]
            store,
            #[weak]
            deb,
            move || install_deb(&store, &deb, &name, &standing)
        ),
    );
}

fn install_deb(store: &Rc<Store>, deb: &Rc<DebPage>, name: &str, standing: &deb::Standing) {
    let plan = deb::install_plan(&deb.path, standing);
    let reason = format!("安裝 {name}");
    let watch = sources::Watch::default();
    deb.busy.set(true);
    *deb.watch.borrow_mut() = Some(watch.clone());
    render_deb(store, deb);
    background(
        move || sources::run_watched(&plan, &reason, &watch),
        glib::clone!(
            #[weak]
            store,
            #[weak]
            deb,
            move |result: Result<(), String>| {
                *deb.watch.borrow_mut() = None;
                match result {
                    // Read again, so that the page says what is now installed; it keeps
                    // working until then.
                    Ok(()) => {
                        count_updates(&store);
                        read_deb(&store, &deb);
                    }
                    Err(err) => {
                        // Empty when the password was not given: back as it was.
                        if !err.is_empty() {
                            say_failed(
                                &store,
                                &err,
                                glib::clone!(
                                    #[weak]
                                    store,
                                    #[weak]
                                    deb,
                                    move || start_deb_install(&store, &deb)
                                ),
                            );
                        }
                        deb.busy.set(false);
                        render_deb(&store, &deb);
                    }
                }
            }
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_systems_updates_do_not_wait_on_the_persons() {
        let entry = |name: &str, from: &str| (name.to_string(), from.to_string(), String::new());
        let found = Updates {
            admin: vec![entry("curl", "apt")],
            user: vec![entry("org.gimp.GIMP", "Flathub"), entry("jq", "brew")],
            snaps: vec!["firefox".into()],
            ..Default::default()
        };
        let plan = update_plan(&found);
        let programs = |commands: &[Vec<String>]| -> Vec<String> {
            commands.iter().map(|command| command[0].clone()).collect()
        };
        assert!(plan.user.is_empty());
        assert!(plan.admin[0].ends_with(&["--only-upgrade".to_string(), "curl".to_string()]));
        assert_eq!(plan.admin.last().unwrap(), &["snap", "refresh"]);
        assert_eq!(programs(&plan.after), ["flatpak", "brew"]);
    }
}
