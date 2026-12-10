//! `nekoland-tasks`: the task manager, in five pages. 處理程序: meters across the top, the
//! CPU, memory, disks, network and GPU over the last minute, and below them each application
//! with its processes, then the user's other processes; a meter, pressed, sorts the table by
//! what it measures. 效能: each of those devices with what the machine says of it. 詳細資料:
//! every process on the machine. 啟動: what starts at login. 服務: systemd's services.
//! 結束 asks an application to quit, or a process to end; 強制結束 kills it.

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    rc::Rc,
    time::{Duration, Instant},
};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use nekoland_ui::alert;
#[path = "tasks/details.rs"]
mod details;
use common::gpu;
use common::ipc;
use nekoland_ui::program;
use common::rest;
#[path = "tasks/perf.rs"]
mod perf;
use common::proc;
#[path = "tasks/services.rs"]
mod services;
#[path = "tasks/startup.rs"]
mod startup;
#[path = "tasks/table.rs"]
mod table;

use proc::{Machine, Proc};

const APP_ID: &str = "io.github.koukeneko.Nekoland.Tasks";
/// Names the page to open on, as `performance`, and after a colon the device on it, as
/// `performance:gpu`: for what opens the task manager to show one thing, and for screenshots.
const PAGE_ENV: &str = "NEKOLAND_TASKS_PAGE";
/// How far back the meters draw, in readings a second apart.
const HISTORY: usize = 60;
/// How long a row that was ended stays hidden while what it ended quits; it comes back if
/// that did not.
const ENDING: Duration = Duration::from_secs(5);
/// Readings at 90% or more in a row before a meter is marked as running hot.
const HOT_FOR: usize = 5;
/// How long a reading of the processes is shown again, when only the page changes, before
/// they are read anew.
const FRESH: Duration = Duration::from_millis(1500);
/// What every page stands in from the window's edges by, and what stands between two things
/// side by side.
const MARGIN: i32 = 12;
const GAP: i32 = 8;
/// How high a row of the first page is, which is what the theme makes a row of a table.
const ROW_HEIGHT: i32 = 34;
/// How wide each column of amounts is.
const COLUMN_WIDTH: i32 = 132;
/// How far an amount, and its column's title, stand in from the column's right edge.
const CELL_INSET: i32 = 8;
/// Narrower than this, the pages' switcher moves from the header to the window's foot.
const NARROW: f64 = 860.0;
/// Which of the meters is the GPU's.
const GPU: usize = 4;

/// A meter's readings, the newest last.
type History = Rc<RefCell<VecDeque<f64>>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Processes,
    Performance,
    Details,
    Startup,
    Services,
}

/// The pages: the name `NEKOLAND_TASKS_PAGE` knows each by, its title and its icon.
const PAGES: [(Page, &str, &str, &str); 5] = [
    (Page::Processes, "processes", "處理程序", "view-list-symbolic"),
    (Page::Performance, "performance", "效能", "power-profile-performance-symbolic"),
    (Page::Details, "details", "詳細資料", "view-grid-symbolic"),
    (Page::Startup, "startup", "啟動", "system-shutdown-symbolic"),
    (Page::Services, "services", "服務", "emblem-system-symbolic"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Resource {
    Cpu,
    Memory,
    Disk,
}

const RESOURCES: [Resource; 3] = [Resource::Cpu, Resource::Memory, Resource::Disk];

/// One row of the table: an application with its processes, or one process.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    /// `app:ID` or `pid:N`.
    key: String,
    name: String,
    /// The application's ID, for an application's row.
    app: Option<String>,
    /// The application's row, for one of its processes.
    parent: Option<String>,
    /// The process with the window, or the process itself.
    main: i32,
    pids: Vec<i32>,
    responsive: bool,
    /// Share of the whole machine's CPU, in percent.
    cpu: f64,
    memory: u64,
    /// Bytes a second.
    disk: f64,
}

impl Entry {
    fn amount(&self, resource: Resource) -> f64 {
        match resource {
            Resource::Cpu => self.cpu,
            Resource::Memory => self.memory as f64,
            Resource::Disk => self.disk,
        }
    }

    fn of_apps(&self) -> bool {
        self.app.is_some() || self.parent.is_some()
    }
}

/// A window, as `nekoland msg tasks` tells of it: `pid`, app ID, and 1 if it answers.
#[derive(Debug, PartialEq)]
struct TaskWindow {
    pid: i32,
    app: String,
    responsive: bool,
}

fn parse_windows(reply: &str) -> Vec<TaskWindow> {
    reply
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some(TaskWindow {
                pid: fields.next()?.parse().ok()?,
                app: fields.next()?.to_string(),
                responsive: fields.next()? != "0",
            })
        })
        .collect()
}

/// What a process used since the reading in `before`, `seconds` and `elapsed` clock ticks of
/// every core ago: its share of the whole machine's CPU in percent, and its bytes a second
/// to and from disk.
fn rates(proc: &Proc, before: &HashMap<i32, Proc>, elapsed: f64, seconds: f64) -> (f64, f64) {
    before
        .get(&proc.pid)
        .filter(|old| old.started == proc.started)
        .map_or((0.0, 0.0), |old| {
            (
                proc.ticks.saturating_sub(old.ticks) as f64 / elapsed.max(1.0) * 100.0,
                proc.io
                    .zip(old.io)
                    .map_or(0.0, |(now, then)| now.saturating_sub(then) as f64 / seconds),
            )
        })
}

/// The rows, from this reading and the one `seconds` and `elapsed` clock ticks before: each
/// application, then its processes when it has more than one, then the user's own processes
/// that belong to none.
fn entries(
    procs: &[Proc],
    before: &HashMap<i32, Proc>,
    elapsed: f64,
    seconds: f64,
    windows: &[TaskWindow],
    uid: u32,
) -> Vec<Entry> {
    let windows_of: HashMap<i32, String> = windows
        .iter()
        .map(|window| (window.pid, window.app.clone()))
        .collect();
    let owners = proc::owners(procs, &windows_of);
    let mut apps: Vec<Entry> = Vec::new();
    for window in windows {
        match apps
            .iter_mut()
            .find(|app| app.app.as_deref() == Some(&window.app))
        {
            Some(app) => app.responsive &= window.responsive,
            None => apps.push(Entry {
                key: format!("app:{}", window.app),
                name: window.app.clone(),
                app: Some(window.app.clone()),
                parent: None,
                main: window.pid,
                pids: Vec::new(),
                responsive: window.responsive,
                cpu: 0.0,
                memory: 0,
                disk: 0.0,
            }),
        }
    }
    let mut children = Vec::new();
    let mut background = Vec::new();
    for proc in procs {
        let (cpu, disk) = rates(proc, before, elapsed, seconds);
        let memory = proc.memory.unwrap_or(0);
        let process = |parent: Option<String>| Entry {
            key: format!("pid:{}", proc.pid),
            name: proc.name.clone(),
            app: None,
            parent,
            main: proc.pid,
            pids: vec![proc.pid],
            responsive: true,
            cpu,
            memory,
            disk,
        };
        match owners.get(&proc.pid) {
            Some(owner) => {
                let app = apps
                    .iter_mut()
                    .find(|app| app.app.as_deref() == Some(*owner))
                    .expect("every owner is a window's application");
                app.pids.push(proc.pid);
                app.cpu += cpu;
                app.memory += memory;
                app.disk += disk;
                children.push(process(Some(app.key.clone())));
            }
            // A kernel thread has no memory of its own.
            None if proc.uid == uid && proc.memory.is_some() => background.push(process(None)),
            None => {}
        }
    }
    // A window whose process ended between the two readings.
    apps.retain(|app| !app.pids.is_empty());
    children.retain(|child| {
        apps.iter()
            .any(|app| Some(&app.key) == child.parent.as_ref() && app.pids.len() > 1)
    });
    apps.into_iter().chain(children).chain(background).collect()
}

/// Where each row goes, sorted by `by`, most first: the applications, each followed by its
/// processes, then the other processes.
fn ranks(entries: &[Entry], by: Resource) -> HashMap<String, usize> {
    let most_first = |a: &&Entry, b: &&Entry| {
        b.amount(by)
            .total_cmp(&a.amount(by))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    };
    let mut apps: Vec<&Entry> = entries.iter().filter(|entry| entry.app.is_some()).collect();
    apps.sort_by(most_first);
    let mut background: Vec<&Entry> = entries.iter().filter(|entry| !entry.of_apps()).collect();
    background.sort_by(most_first);
    let mut order = Vec::new();
    for app in apps {
        order.push(app);
        let mut children: Vec<&Entry> = entries
            .iter()
            .filter(|entry| entry.parent.as_ref() == Some(&app.key))
            .collect();
        children.sort_by(most_first);
        order.extend(children);
    }
    order.extend(background);
    order
        .into_iter()
        .enumerate()
        .map(|(rank, entry)| (entry.key.clone(), rank))
        .collect()
}

/// 已開機 and how long, to the minute under a day and to the hour beyond.
fn uptime_text(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3_600 % 24, seconds / 60 % 60);
    match (days, hours) {
        (0, 0) => format!("已開機 {minutes} 分鐘"),
        (0, _) => format!("已開機 {hours} 小時 {minutes} 分鐘"),
        _ => format!("已開機 {days} 天 {hours} 小時"),
    }
}

/// Bytes a second, as `1.2 MB/s`.
fn rate_text(rate: f64) -> String {
    match rate as u64 {
        // `format_size` spells these out, as `12 bytes`, which is long beside `1.2 kB`.
        bytes @ 0..=999 => format!("{bytes} B/s"),
        bytes => format!("{}/s", glib::format_size(bytes)),
    }
}

fn amount_text(resource: Resource, amount: f64) -> String {
    match resource {
        Resource::Cpu => format!("{amount:.1}%"),
        Resource::Memory => glib::format_size(amount as u64).to_string(),
        Resource::Disk if amount < 1.0 => String::new(),
        Resource::Disk => rate_text(amount),
    }
}

/// A curve of `history`, the newest at the right. `full` is the amount at its top; None for
/// the largest it holds. Drawn as the menu bar's panels draw theirs: the curve over a fill that
/// fades down from it, and, where no frame marks the top, a dotted line there.
fn curve(history: &History, full: Option<f64>, height: i32, framed: bool) -> gtk::DrawingArea {
    const LINE: f64 = 1.5;
    let graph = gtk::DrawingArea::builder().content_height(height).build();
    let points = history.clone();
    graph.set_draw_func(move |graph, cr, width, height| {
        let points = points.borrow();
        let top = full.unwrap_or_else(|| points.iter().copied().fold(1.0, f64::max));
        let (width, height) = (width as f64, height as f64);
        let ink = graph.color();
        let (red, green, blue) = (ink.red().into(), ink.green().into(), ink.blue().into());
        let alpha: f64 = ink.alpha().into();
        if !framed {
            cr.set_source_rgba(red, green, blue, alpha * 0.2);
            cr.set_line_width(1.0);
            cr.set_dash(&[2.0, 3.0], 0.0);
            cr.move_to(0.0, 0.5);
            cr.line_to(width, 0.5);
            let _ = cr.stroke();
            cr.set_dash(&[], 0.0);
        }
        let (floor, height) = (height, if framed { height } else { height - 2.0 });
        let step = width / (HISTORY - 1) as f64;
        let start = width - step * (points.len().max(1) - 1) as f64;
        let at = |index: usize, amount: f64| {
            (
                start + step * index as f64,
                floor - LINE / 2.0 - (height - LINE) * (amount / top).clamp(0.0, 1.0),
            )
        };
        for (index, amount) in points.iter().enumerate() {
            let (x, y) = at(index, *amount);
            if index == 0 {
                cr.move_to(x, y);
            } else {
                cr.line_to(x, y);
            }
        }
        if points.is_empty() {
            return;
        }
        let path = cr.copy_path();
        cr.line_to(width, floor);
        cr.line_to(start, floor);
        cr.close_path();
        let fade = gtk::cairo::LinearGradient::new(0.0, floor - height, 0.0, floor);
        fade.add_color_stop_rgba(0.0, red, green, blue, alpha * 0.3);
        fade.add_color_stop_rgba(1.0, red, green, blue, alpha * 0.02);
        // A failed fill or stroke leaves the curve blank, with nothing better to show.
        let _ = cr.set_source(&fade);
        let _ = cr.fill();
        if let Ok(path) = path {
            cr.append_path(&path);
        }
        cr.set_source_rgba(red, green, blue, alpha);
        cr.set_line_width(LINE);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        let _ = cr.stroke();
    });
    graph
}

/// The line under a page's list: what it counts, and what else there is to say of it.
fn footer(labels: &[&gtk::Label]) -> gtk::Box {
    let line = gtk::Box::builder()
        .spacing(GAP)
        .margin_top(GAP - 2)
        .margin_bottom(GAP - 2)
        .margin_start(MARGIN)
        .margin_end(MARGIN)
        .build();
    for label in labels {
        for class in ["caption", "dim-label", "numeric"] {
            label.add_css_class(class);
        }
        line.append(*label);
    }
    let footer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    footer.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    footer.append(&line);
    footer
}

/// A meter: what it measures now, over a curve of the last minute. All are buttons, drawn
/// alike by the theme; the ones that sort the table are the ones that can be pressed.
struct Meter {
    root: gtk::ToggleButton,
    title: gtk::Label,
    value: gtk::Label,
    graph: gtk::DrawingArea,
    history: History,
    /// The amount at the top of the curve; None for the largest it has seen.
    full: Option<f64>,
}

impl Meter {
    fn new(title: &str, full: Option<f64>) -> Self {
        let title = gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .css_classes(["caption"])
            .build();
        let value = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["title-3", "numeric"])
            .build();
        let history: History = Rc::new(RefCell::new(VecDeque::with_capacity(HISTORY)));
        let graph = curve(&history, full, 28, false);
        graph.set_margin_top(4);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.append(&title);
        content.append(&value);
        content.append(&graph);
        let root = gtk::ToggleButton::builder()
            .child(&content)
            .hexpand(true)
            .css_classes(["tm-meter"])
            .build();
        Self {
            root,
            title,
            value,
            graph,
            history,
            full,
        }
    }

    fn push(&self, amount: f64, text: &str) {
        let mut history = self.history.borrow_mut();
        if history.len() == HISTORY {
            history.pop_front();
        }
        history.push_back(amount);
        // Only a share can run hot: a rate has no most.
        let hot = self.full.is_some()
            && history.len() >= HOT_FOR
            && history.iter().rev().take(HOT_FOR).all(|amount| *amount >= 90.0);
        drop(history);
        self.value.set_label(text);
        if hot {
            self.value.add_css_class("error");
        } else {
            self.value.remove_css_class("error");
        }
        self.graph.queue_draw();
    }

    /// The curve's last point down to where it now is, as soon as something is ended.
    fn drop_by(&self, amount: f64) {
        if let Some(last) = self.history.borrow_mut().back_mut() {
            *last = (*last - amount).max(0.0);
        }
        self.graph.queue_draw();
    }
}

/// A row's widgets. A row is made for every process, seen or not, so it is made of as few
/// as will do: the amounts are one widget, and what only some rows need is made for those.
struct Row {
    row: gtk::ListBoxRow,
    revealer: gtk::Revealer,
    line: gtk::Box,
    /// What opens an application's processes; its other rows have none.
    expander: Option<gtk::Button>,
    name: gtk::Label,
    /// 沒有回應 and the button to force the application to quit, once it has not answered.
    stuck: OnceCell<(gtk::Label, gtk::Button)>,
    amounts: gtk::DrawingArea,
    cells: Rc<RefCell<[Amount; RESOURCES.len()]>>,
}

/// A resource's cell in a row: its amount over a bar as long as its share of the longest.
#[derive(Default)]
struct Amount {
    text: String,
    /// The share drawn, the one it moves from, and the one it moves to, while the bars move
    /// to another resource.
    shown: f64,
    from: f64,
    to: f64,
}
/// The pane with the selected row's details.
struct Info {
    root: gtk::Box,
    icon: gtk::Image,
    name: gtk::Label,
    /// Each of FACTS: its title and value.
    facts: Vec<(gtk::Label, gtk::Label)>,
}

const FACTS: [&str; 9] = [
    "PID",
    "程序",
    "執行緒",
    "使用者",
    "開始時間",
    "路徑",
    "命令列",
    "連接埠",
    "開啟的檔案",
];
/// The open files listed; the rest are counted.
const FILES_SHOWN: usize = 20;

impl Info {
    fn new() -> Self {
        let icon = gtk::Image::builder()
            .pixel_size(32)
            .halign(gtk::Align::Start)
            .build();
        let name = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["title-4"])
            .build();
        let grid = gtk::Grid::builder()
            .row_spacing(GAP)
            .column_spacing(MARGIN)
            .build();
        let facts = FACTS
            .iter()
            .enumerate()
            .map(|(row, title)| {
                let title = gtk::Label::builder()
                    .label(*title)
                    .xalign(0.0)
                    .yalign(0.0)
                    .css_classes(["dim-label"])
                    .build();
                let value = gtk::Label::builder()
                    .xalign(0.0)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .selectable(true)
                    .hexpand(true)
                    .css_classes(["numeric"])
                    .build();
                grid.attach(&title, 0, row as i32, 1, 1);
                grid.attach(&value, 1, row as i32, 1, 1);
                (title, value)
            })
            .collect();
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(GAP)
            .margin_top(MARGIN)
            .margin_bottom(MARGIN)
            .margin_start(MARGIN)
            .margin_end(MARGIN)
            .build();
        root.append(&icon);
        root.append(&name);
        root.append(&grid);
        Self {
            root,
            icon,
            name,
            facts,
        }
    }
}

/// The processes as read the last two times: what each used is worked out between the two.
struct Readings {
    before: HashMap<i32, Proc>,
    then: Instant,
    last: Vec<Proc>,
    at: Instant,
}

struct Tasks {
    window: adw::ApplicationWindow,
    stack: adw::ViewStack,
    list: gtk::ListBox,
    split: adw::OverlaySplitView,
    search: gtk::SearchEntry,
    search_bar: gtk::SearchBar,
    /// The header's buttons, which each page gives its own use, or none: 結束, 資訊, ⋯ and
    /// the search.
    end: gtk::Button,
    show_info: gtk::ToggleButton,
    more: gtk::MenuButton,
    find: gtk::ToggleButton,
    /// CPU, memory, disks, network, GPU.
    meters: Vec<Meter>,
    meter_grid: gtk::Grid,
    /// Whether the window is narrower than NARROW.
    narrow: Cell<bool>,
    columns: Vec<gtk::Label>,
    count: gtk::Label,
    uptime: gtk::Label,
    info: Info,
    sort: Cell<Resource>,
    /// The bars moving from one resource to another.
    tween: OnceCell<adw::TimedAnimation>,
    rows: RefCell<HashMap<String, Row>>,
    entries: RefCell<HashMap<String, Entry>>,
    ranks: RefCell<HashMap<String, usize>>,
    expanded: RefCell<HashSet<String>>,
    ended: RefCell<HashMap<String, Instant>>,
    /// Each application's name and icon, by its ID.
    apps: RefCell<HashMap<String, (String, Option<gio::Icon>)>>,
    /// The pages after the first, each made when it is first shown.
    performance: OnceCell<Rc<perf::Performance>>,
    details: OnceCell<details::Details>,
    startup: OnceCell<Rc<startup::Startup>>,
    services: OnceCell<Rc<services::Services>>,
    /// The machine as last read, and when.
    before: RefCell<(Machine, Instant)>,
    procs: RefCell<Readings>,
    gpu: RefCell<Option<gpu::Gpu>>,
    /// Set while the GPU is being read, and for good once a reading finds the machine has none.
    reading_gpu: Cell<bool>,
    /// What the GPU's clients read last and when, which Intel's figure is counted from.
    drm: RefCell<(gpu::Engines, Option<Instant>)>,
    uid: u32,
    clock_ticks: u64,
}

thread_local! {
    static TASKS: RefCell<Option<Rc<Tasks>>> = const { RefCell::new(None) };
}

impl Tasks {
    fn open(app: &adw::Application) -> Rc<Self> {
        let (meters, meter_grid) = Self::meters();
        let (columns_row, columns) = Self::columns_row();
        let (stack, list, count, uptime) = Self::pages(&meter_grid, &columns_row);

        let info = Info::new();
        let split = adw::OverlaySplitView::builder()
            .sidebar_position(gtk::PackType::End)
            .show_sidebar(false)
            .min_sidebar_width(260.0)
            .max_sidebar_width(300.0)
            .content(&stack)
            // Scrolled, or a long path in it makes the window taller even while it is hidden.
            .sidebar(
                &gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .child(&info.root)
                    .build(),
            )
            .build();

        let (header, switcher_bar, end, show_info, more, search, search_bar, find) =
            Self::header(&stack, &split);
        let (window, narrow) = Self::window(app, &header, &search_bar, &split, &switcher_bar);

        let now = Instant::now();
        let tasks = Rc::new(Self {
            window,
            stack,
            list,
            split,
            search,
            search_bar,
            end,
            show_info,
            more,
            find,
            meters,
            meter_grid,
            narrow: Cell::new(false),
            columns,
            count,
            uptime,
            info,
            sort: Cell::new(Resource::Cpu),
            tween: OnceCell::new(),
            rows: RefCell::default(),
            entries: RefCell::default(),
            ranks: RefCell::default(),
            expanded: RefCell::default(),
            ended: RefCell::default(),
            apps: RefCell::default(),
            performance: OnceCell::new(),
            details: OnceCell::new(),
            startup: OnceCell::new(),
            services: OnceCell::new(),
            before: RefCell::new((proc::read_machine(), now)),
            procs: RefCell::new(Readings {
                before: HashMap::new(),
                then: now,
                last: proc::read_procs(),
                at: now,
            }),
            gpu: RefCell::new(None),
            reading_gpu: Cell::new(false),
            drm: RefCell::default(),
            // SAFETY: neither call has preconditions.
            uid: unsafe { libc::getuid() },
            clock_ticks: u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).unwrap_or(100),
        });
        tasks.start(&narrow);
        tasks
    }

    /// The meters over the list, CPU, memory, disks, network and GPU, and the grid they are
    /// laid in.
    fn meters() -> (Vec<Meter>, gtk::Grid) {
        let meters: Vec<Meter> = [
            ("CPU", Some(100.0)),
            ("記憶體", Some(100.0)),
            ("磁碟", None),
            ("網路", None),
            ("GPU", Some(100.0)),
        ]
        .into_iter()
        .map(|(title, full)| Meter::new(title, full))
        .collect();
        for meter in &meters[1..RESOURCES.len()] {
            meter.root.set_group(Some(&meters[0].root));
        }
        // What the network and the GPU carry is not known process by process, so there is
        // nothing for these two to sort.
        for meter in &meters[RESOURCES.len()..] {
            meter.root.set_can_target(false);
            meter.root.set_focusable(false);
        }
        let meter_grid = gtk::Grid::builder()
            .column_spacing(GAP)
            .row_spacing(GAP)
            .column_homogeneous(true)
            .margin_top(MARGIN)
            .margin_bottom(MARGIN)
            .margin_start(MARGIN)
            .margin_end(MARGIN)
            .build();
        (meters, meter_grid)
    }

    /// The row of column headings over the list, and the headings of its amounts.
    fn columns_row() -> (gtk::Box, Vec<gtk::Label>) {
        let columns_row = gtk::Box::builder()
            .spacing(GAP)
            .margin_top(GAP - 2)
            .margin_bottom(GAP - 2)
            .margin_start(MARGIN)
            .margin_end(MARGIN)
            .build();
        columns_row.append(
            &gtk::Label::builder()
                .label("名稱")
                .xalign(0.0)
                .hexpand(true)
                // Past the arrow and the icon, over the names.
                .margin_start(2 * (16 + GAP))
                .css_classes(["caption-heading", "dim-label"])
                .build(),
        );
        let columns: Vec<gtk::Label> = RESOURCES
            .iter()
            .map(|_| {
                let label = gtk::Label::builder()
                    .xalign(1.0)
                    .width_request(COLUMN_WIDTH - CELL_INSET)
                    .margin_end(CELL_INSET)
                    .css_classes(["caption-heading"])
                    .build();
                columns_row.append(&label);
                label
            })
            .collect();
        (columns_row, columns)
    }

    /// The pages, the first of them the processes' with its list, count and uptime; the
    /// others are filled when first shown.
    fn pages(
        meter_grid: &gtk::Grid,
        columns_row: &gtk::Box,
    ) -> (adw::ViewStack, gtk::ListBox, gtk::Label, gtk::Label) {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["tm-list"])
            .build();
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();
        let count = gtk::Label::builder().xalign(0.0).hexpand(true).build();
        let uptime = gtk::Label::builder().xalign(1.0).build();
        let processes = gtk::Box::new(gtk::Orientation::Vertical, 0);
        processes.append(meter_grid);
        processes.append(columns_row);
        processes.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        processes.append(&scrolled);
        processes.append(&footer(&[&count, &uptime]));

        let stack = adw::ViewStack::new();
        for (page, name, title, icon) in PAGES {
            if page == Page::Processes {
                stack.add_titled_with_icon(&processes, Some(name), title, icon);
            } else {
                stack.add_titled_with_icon(&adw::Bin::new(), Some(name), title, icon);
            }
        }
        (stack, list, count, uptime)
    }

    /// The header: its buttons, 結束, 資訊, ⋯ and the search, with the bar the search
    /// opens, and the switcher between the pages, which a narrow window moves to the bottom.
    fn header(
        stack: &adw::ViewStack,
        split: &adw::OverlaySplitView,
    ) -> (
        adw::HeaderBar,
        adw::ViewSwitcherBar,
        gtk::Button,
        gtk::ToggleButton,
        gtk::MenuButton,
        gtk::SearchEntry,
        gtk::SearchBar,
        gtk::ToggleButton,
    ) {
        let end = gtk::Button::builder()
            .label("結束")
            .action_name("win.end")
            .css_classes(["suggested-action"])
            .build();
        let show_info = gtk::ToggleButton::builder()
            .icon_name("sidebar-show-right-symbolic")
            .tooltip_text("資訊")
            .build();
        show_info
            .bind_property("active", split, "show-sidebar")
            .bidirectional()
            .build();
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("更多")
            .build();
        let search = gtk::SearchEntry::builder()
            .placeholder_text("搜尋")
            .hexpand(true)
            .build();
        let search_bar = gtk::SearchBar::builder()
            .child(&adw::Clamp::builder().maximum_size(360).child(&search).build())
            .build();
        // Not typed into from anywhere in the window: capturing keys keeps the field's
        // text input on, and with it on, the window's menus close as soon as they open.
        search_bar.connect_entry(&search);
        let find = gtk::ToggleButton::builder()
            .icon_name("system-search-symbolic")
            .tooltip_text("搜尋")
            .build();
        find.bind_property("active", &search_bar, "search-mode-enabled")
            .bidirectional()
            .build();
        let switcher = adw::ViewSwitcher::builder()
            .stack(stack)
            .policy(adw::ViewSwitcherPolicy::Wide)
            .build();
        let switcher_bar = adw::ViewSwitcherBar::builder().stack(stack).build();
        let header = adw::HeaderBar::builder().title_widget(&switcher).build();
        header.pack_start(&end);
        header.pack_start(&show_info);
        header.pack_start(&more);
        header.pack_end(&find);
        (header, switcher_bar, end, show_info, more, search, search_bar, find)
    }

    /// The window around the header, the search bar and the pages, with the breakpoint
    /// that folds it when it is narrow, and the keys for the search and the pane.
    fn window(
        app: &adw::Application,
        header: &adw::HeaderBar,
        search_bar: &gtk::SearchBar,
        split: &adw::OverlaySplitView,
        switcher_bar: &adw::ViewSwitcherBar,
    ) -> (adw::ApplicationWindow, adw::Breakpoint) {
        let view = adw::ToolbarView::new();
        view.add_top_bar(header);
        view.add_top_bar(search_bar);
        view.set_content(Some(split));
        view.add_bottom_bar(switcher_bar);

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("工作管理員")
            .default_width(1000)
            .default_height(680)
            .width_request(640)
            .height_request(400)
            .content(&view)
            .build();
        // A narrow window has no room for the switcher between the header's buttons, nor
        // for the pane beside the pages.
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            NARROW,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(switcher_bar, "reveal", Some(&true.to_value()));
        narrow.add_setter(header, "title-widget", Some(&None::<gtk::Widget>.to_value()));
        narrow.add_setter(split, "collapsed", Some(&true.to_value()));
        window.add_breakpoint(narrow.clone());
        app.set_accels_for_action("win.search", &["<Control>f"]);
        app.set_accels_for_action("win.info", &["<Control>i"]);
        (window, narrow)
    }

    /// Follows the window's width, opens the page asked for, and starts reading the
    /// machine, then shows the window.
    fn start(self: &Rc<Self>, narrow: &adw::Breakpoint) {
        let tasks = self;
        let narrowed = |is_narrow: bool| {
            glib::clone!(
                #[weak]
                tasks,
                move |_: &adw::Breakpoint| {
                    tasks.narrow.set(is_narrow);
                    tasks.lay_meters();
                }
            )
        };
        narrow.connect_apply(narrowed(true));
        narrow.connect_unapply(narrowed(false));
        tasks.connect();
        tasks.lay_meters();
        tasks.show_sort();
        if let Ok(asked) = std::env::var(PAGE_ENV) {
            let (page, device) = asked.split_once(':').unwrap_or((&asked, ""));
            if PAGES.iter().any(|(_, name, ..)| *name == page) {
                tasks.stack.set_visible_child_name(page);
            }
            if let Some(performance) = tasks.performance.get().filter(|_| !device.is_empty()) {
                performance.choose_named(device);
            }
        }
        tasks.show_page();
        TASKS.set(Some(tasks.clone()));
        tasks.window.connect_close_request(|_| {
            TASKS.set(None);
            glib::Propagation::Proceed
        });
        // The first rates from a short wait, so that the window is not empty for a second.
        glib::timeout_add_local_once(
            Duration::from_millis(250),
            glib::clone!(
                #[weak]
                tasks,
                move || tasks.refresh()
            ),
        );
        glib::timeout_add_seconds_local(
            1,
            glib::clone!(
                #[weak]
                tasks,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    tasks.refresh();
                    glib::ControlFlow::Continue
                }
            ),
        );
        tasks.window.present();
        GtkWindowExt::set_focus(&tasks.window, gtk::Widget::NONE);
    }

    fn connect(self: &Rc<Self>) {
        let moved = adw::CallbackAnimationTarget::new(glib::clone!(
            #[weak(rename_to = tasks)]
            self,
            move |progress| tasks.move_bars(progress)
        ));
        let tween = adw::TimedAnimation::new(&self.list, 0.0, 1.0, 200, moved);
        let _ = self.tween.set(tween);
        for (resource, meter) in RESOURCES.iter().zip(&self.meters) {
            meter.root.set_active(*resource == self.sort.get());
            let resource = *resource;
            meter.root.connect_toggled(glib::clone!(
                #[weak(rename_to = tasks)]
                self,
                move |toggle| {
                    if toggle.is_active() {
                        tasks.sort.set(resource);
                        tasks.show_sort();
                    }
                }
            ));
        }
        self.stack.connect_visible_child_notify(glib::clone!(
            #[weak(rename_to = tasks)]
            self,
            move |_| tasks.show_page()
        ));
        self.connect_list();
        self.search.connect_search_changed(glib::clone!(
            #[weak(rename_to = tasks)]
            self,
            move |_| {
                tasks.filter();
                if let Some(details) = tasks.details.get() {
                    details.table.list();
                }
                if let Some(services) = tasks.services.get() {
                    services.refilter();
                }
            }
        ));
        self.split.connect_show_sidebar_notify(glib::clone!(
            #[weak(rename_to = tasks)]
            self,
            move |_| {
                tasks.lay_meters();
                tasks.show_amounts();
                tasks.show_selection();
            }
        ));

        self.connect_menu();
        self.list.add_controller(end_on_delete());
        self.add_actions();
    }

    /// The list's order, filter and section headings, and what choosing a row shows.
    fn connect_list(self: &Rc<Self>) {
        self.list.set_sort_func(glib::clone!(
            #[weak(rename_to = tasks)]
            self,
            #[upgrade_or]
            gtk::Ordering::Equal,
            move |a, b| {
                let ranks = tasks.ranks.borrow();
                let rank = |row: &gtk::ListBoxRow| ranks.get(row.widget_name().as_str()).copied();
                rank(a).cmp(&rank(b)).into()
            }
        ));
        self.list.set_filter_func(glib::clone!(
            #[weak(rename_to = tasks)]
            self,
            #[upgrade_or]
            true,
            move |row| tasks.shows(row.widget_name().as_str())
        ));
        self.list.set_header_func(glib::clone!(
            #[weak(rename_to = tasks)]
            self,
            move |row, before| {
                let entries = tasks.entries.borrow();
                let of_apps =
                    |row: &gtk::ListBoxRow| entries.get(row.widget_name().as_str()).map(Entry::of_apps);
                let section = of_apps(row);
                if before.and_then(of_apps) == section {
                    row.set_header(gtk::Widget::NONE);
                    return;
                }
                let title = if section == Some(true) {
                    "應用程式"
                } else {
                    "背景處理程序"
                };
                if row
                    .header()
                    .and_downcast::<gtk::Label>()
                    .is_some_and(|header| header.label() == title)
                {
                    return;
                }
                row.set_header(Some(
                    &gtk::Label::builder()
                        .label(title)
                        .xalign(0.0)
                        .margin_top(MARGIN)
                        .margin_bottom(GAP / 2)
                        .margin_start(MARGIN)
                        .css_classes(["caption-heading", "dim-label"])
                        .build(),
                ));
            }
        ));
        self.list.connect_selected_rows_changed(glib::clone!(
            #[weak(rename_to = tasks)]
            self,
            move |_| tasks.show_selection()
        ));
    }

    /// The menu a secondary click on a row opens, for the row it chooses.
    fn connect_menu(self: &Rc<Self>) {
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        click.connect_pressed(glib::clone!(
            #[weak(rename_to = tasks)]
            self,
            move |click, _, x, y| {
                let Some(row) = tasks.list.row_at_y(y as i32) else {
                    return;
                };
                click.set_state(gtk::EventSequenceState::Claimed);
                tasks.list.select_row(Some(&row));
                let popover = gtk::PopoverMenu::from_model(Some(&menu(true)));
                // On the page around the list, as a list box gives a popover no place.
                let Some(content) = tasks.stack.visible_child() else {
                    return;
                };
                let point = tasks
                    .list
                    .compute_point(&content, &gtk::graphene::Point::new(x as f32, y as f32))
                    .unwrap_or_else(|| gtk::graphene::Point::new(x as f32, y as f32));
                popover.set_parent(&content);
                popover.set_has_arrow(false);
                popover.set_halign(gtk::Align::Start);
                popover.set_pointing_to(Some(&gdk::Rectangle::new(
                    point.x() as i32,
                    point.y() as i32,
                    1,
                    1,
                )));
                popover.connect_closed(|popover| {
                    // Unparented once its action has run, as closing comes before it.
                    let popover = popover.clone();
                    glib::idle_add_local_once(move || popover.unparent());
                });
                popover.popup();
            }
        ));
        self.list.add_controller(click);
    }

    /// The window's actions, which the header's buttons, the menus and the keys run.
    fn add_actions(self: &Rc<Self>) {
        let action = |name: &str, run: fn(&Rc<Self>)| {
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(glib::clone!(
                #[weak(rename_to = tasks)]
                self,
                move |_, _| run(&tasks)
            ));
            self.window.add_action(&action);
        };
        action("end", Self::end_selected);
        action("force-quit", |tasks| {
            if let Some(entry) = tasks.target() {
                tasks.ask_force_quit(entry);
            }
        });
        action("info", |tasks| tasks.split.set_show_sidebar(true));
        action("search", |tasks| {
            if tasks.find.is_sensitive() {
                tasks.search_bar.set_search_mode(true);
                tasks.search.grab_focus();
            }
        });
        for (name, verb, named) in [("start", "start", "啟動"), ("restart", "restart", "重新啟動")] {
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(glib::clone!(
                #[weak(rename_to = tasks)]
                self,
                move |_, _| {
                    if let Some(services) = tasks.services.get() {
                        services.run(verb, named);
                    }
                }
            ));
            self.window.add_action(&action);
        }
    }

    fn page(&self) -> Page {
        let name = self.stack.visible_child_name();
        PAGES
            .iter()
            .find(|(_, known, ..)| name.as_deref() == Some(*known))
            .map_or(Page::Processes, |(page, ..)| *page)
    }

    /// What is searched for, in lower case, as the pages made later ask for it.
    fn query(&self) -> impl Fn() -> String + 'static {
        let search = self.search.clone();
        move || search.text().trim().to_lowercase()
    }

    /// Makes the page that now shows, the first time it does; gives the header's buttons
    /// their use on it; and fills it, as the others are left alone while they do not show.
    fn show_page(self: &Rc<Self>) {
        let page = self.page();
        // Rows are most of what this program keeps in memory: a table that was left is
        // emptied, and 詳細資料, the largest, has the first page's rows let go as well.
        if page == Page::Details {
            self.show_entries(Vec::new());
        }
        if let Some(details) = self.details.get().filter(|_| page != Page::Details) {
            details.table.clear();
        }
        if let Some(services) = self.services.get().filter(|_| page != Page::Services) {
            services.clear();
        }
        // What that freed goes back to the system, which the allocator would keep otherwise.
        rest::hand_back();
        let place = self.stack.visible_child().and_downcast::<adw::Bin>();
        let put = |child: &gtk::Widget| {
            if let Some(place) = &place {
                place.set_child(Some(child));
            }
        };
        match page {
            Page::Processes => {}
            Page::Performance => {
                if self.performance.get().is_none() {
                    let curves = self
                        .meters
                        .iter()
                        .map(|meter| (meter.history.clone(), meter.full))
                        .collect();
                    let performance = perf::Performance::new(curves);
                    put(performance.root.upcast_ref());
                    performance.choose_named("");
                    let _ = self.performance.set(performance);
                    self.show_performance();
                }
            }
            Page::Details => {
                self.details.get_or_init(|| {
                    let details = details::Details::new(self.query());
                    details.table.connect_selected(glib::clone!(
                        #[weak(rename_to = tasks)]
                        self,
                        move || tasks.show_selection()
                    ));
                    details.table.view.add_controller(end_on_delete());
                    put(details.root.upcast_ref());
                    details
                });
            }
            Page::Startup => {
                let startup = self.startup.get_or_init(|| {
                    let startup = startup::Startup::new();
                    put(startup.root.upcast_ref());
                    startup
                });
                startup.show();
            }
            Page::Services => {
                let services = self.services.get_or_init(|| {
                    let services = services::Services::new(
                        self.query(),
                        glib::clone!(
                            #[weak(rename_to = tasks)]
                            self,
                            move || tasks.show_selection()
                        ),
                    );
                    put(services.root.upcast_ref());
                    services
                });
                services.refresh();
            }
        }
        let of_processes = matches!(page, Page::Processes | Page::Details);
        let of_services = page == Page::Services;
        self.end.set_label(if of_services { "停止" } else { "結束" });
        // Kept in its place, so that the buttons after it stay in theirs.
        self.end.set_child_visible(of_processes || of_services);
        self.show_info.set_sensitive(of_processes);
        self.more.set_sensitive(of_processes || of_services);
        self.more.set_menu_model(Some(&if of_services {
            services_menu()
        } else {
            menu(false)
        }));
        self.find.set_sensitive(of_processes || of_services);
        if !of_processes {
            self.split.set_show_sidebar(false);
        }
        if !(of_processes || of_services) {
            self.search_bar.set_search_mode(false);
        }
        if of_processes {
            self.show_processes(true);
        }
        self.show_selection();
    }

    /// Reads the machine again for the meters, whichever page shows, so that their curves
    /// are whole; and what the page that shows needs besides.
    fn refresh(self: &Rc<Self>) {
        let machine = proc::read_machine();
        let now = Instant::now();
        {
            let (before, then) = &*self.before.borrow();
            let seconds = now.duration_since(*then).as_secs_f64().max(0.001);
            let elapsed = machine.total.saturating_sub(before.total);
            let busy = machine.busy.saturating_sub(before.busy);
            let cpu = busy as f64 / elapsed.max(1) as f64 * 100.0;
            self.meters[0].push(cpu, &format!("{cpu:.0}%"));
            let used = machine.memory_total.saturating_sub(machine.memory_available);
            self.meters[1].push(
                used as f64 / machine.memory_total.max(1) as f64 * 100.0,
                &format!(
                    "{} / {}",
                    glib::format_size(used),
                    glib::format_size(machine.memory_total)
                ),
            );
            for (meter, (now, then)) in self.meters[2..GPU]
                .iter()
                .zip([(machine.disk, before.disk), (machine.network, before.network)])
            {
                let rate = now.saturating_sub(then) as f64 / seconds;
                meter.push(rate, &rate_text(rate));
            }
        }
        self.before.replace((machine, now));
        match self.page() {
            Page::Processes => {
                self.read_gpu();
                self.show_processes(false);
            }
            Page::Performance => {
                self.read_gpu();
                self.show_performance();
            }
            Page::Details => self.show_processes(false),
            Page::Startup => {}
            Page::Services => {
                if let Some(services) = self.services.get() {
                    services.refresh();
                }
            }
        }
    }

    /// Asks for the GPU's reading off the main thread, as `nvidia-smi` takes longer than a
    /// frame: one at a time, and only while a page that shows it is open, so its curve
    /// stands still meanwhile.
    fn read_gpu(self: &Rc<Self>) {
        if self.reading_gpu.replace(true) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = tasks)]
            self,
            async move {
                // Intel's and the like are counted from one reading of their clients to the
                // next, timed where the clients are read; left unread while AMD's or NVIDIA's
                // answers, they start counting again when it does not.
                let (mut engines, at) = tasks.drm.take();
                let read = gio::spawn_blocking(move || {
                    let discrete = gpu::read_amd().or_else(gpu::read_nvidia);
                    if discrete.is_some() {
                        return (discrete, engines, None);
                    }
                    let now = Instant::now();
                    let seconds = at.map_or(0.0, |at| now.duration_since(at).as_secs_f64());
                    (gpu::read_drm(&mut engines, seconds).0.into_iter().next(), engines, Some(now))
                });
                let Ok((reading, engines, read_at)) = read.await else {
                    tasks.reading_gpu.set(false);
                    return;
                };
                let first = at.is_none() && read_at.is_some();
                tasks.drm.replace((engines, read_at));
                let Some(reading) = reading else {
                    // A machine with none is not asked again; one whose reading failed is, as
                    // is one whose clients were read for the first time.
                    tasks.reading_gpu.set(tasks.gpu.borrow().is_none() && !first);
                    return;
                };
                tasks.reading_gpu.set(false);
                let meter = &tasks.meters[GPU];
                meter.title.set_label(&match reading.temperature {
                    Some(degrees) => format!("GPU · {degrees:.0} °C"),
                    None => "GPU".to_string(),
                });
                let percent = reading.usage * 100.0;
                meter.push(percent, &format!("{percent:.0}%"));
                if tasks.gpu.replace(Some(reading)).is_none() {
                    tasks.lay_meters();
                }
            }
        ));
    }

    /// The meters in one row, or in rows of two or three where the window, or the pane
    /// beside them, leaves each too little room; the GPU's among them once there is one.
    fn lay_meters(&self) {
        let shown = if self.gpu.borrow().is_some() {
            &self.meters[..]
        } else {
            &self.meters[..GPU]
        };
        let per_row = match shown.len() {
            count if !(self.narrow.get() || self.split.shows_sidebar()) => count,
            count if count > 4 => 3,
            _ => 2,
        };
        for meter in &self.meters {
            if meter.root.parent().is_some() {
                self.meter_grid.remove(&meter.root);
            }
        }
        for (index, meter) in shown.iter().enumerate() {
            self.meter_grid
                .attach(&meter.root, (index % per_row) as i32, (index / per_row) as i32, 1, 1);
        }
    }

    fn show_performance(&self) {
        if let Some(performance) = self.performance.get() {
            performance.refresh(&self.before.borrow().0, self.gpu.borrow().as_ref());
        }
    }

    /// Shows the processes on the page that shows, 處理程序 or 詳細資料: read again, unless
    /// `kept` and the last reading is still fresh, as when only the page changed.
    fn show_processes(self: &Rc<Self>, kept: bool) {
        {
            let mut readings = self.procs.borrow_mut();
            if !kept || readings.at.elapsed() > FRESH {
                let last = std::mem::replace(&mut readings.last, proc::read_procs());
                readings.before = last.into_iter().map(|proc| (proc.pid, proc)).collect();
                readings.then = std::mem::replace(&mut readings.at, Instant::now());
            }
        }
        let list = {
            let readings = self.procs.borrow();
            let seconds = readings.at.duration_since(readings.then).as_secs_f64().max(0.001);
            // By the clock, as the machine's own count of ticks is read at another moment.
            let elapsed = seconds * self.clock_ticks as f64 * self.before.borrow().0.cores.max(1) as f64;
            if self.page() == Page::Details {
                if let Some(details) = self.details.get() {
                    details.show(&readings.last, &readings.before, elapsed, seconds);
                }
                None
            } else {
                let windows = ipc::msg("tasks")
                    .map(|reply| parse_windows(&reply))
                    .unwrap_or_default();
                Some(entries(
                    &readings.last,
                    &readings.before,
                    elapsed,
                    seconds,
                    &windows,
                    self.uid,
                ))
            }
        };
        if let Some(list) = list {
            self.show_entries(list);
        }
        self.show_selection();
    }

    /// The first page's rows, from the entries read.
    fn show_entries(self: &Rc<Self>, mut list: Vec<Entry>) {
        for entry in &mut list {
            if let Some(app) = &entry.app {
                entry.name = self.app_name(app).0;
            }
        }
        let processes: usize = list
            .iter()
            .filter(|entry| entry.parent.is_none())
            .map(|entry| entry.pids.len())
            .sum();
        self.count.set_label(&format!("{processes} 個程序"));
        self.uptime
            .set_label(&proc::uptime().map(uptime_text).unwrap_or_default());
        self.ranks.replace(ranks(&list, self.sort.get()));
        self.ended.borrow_mut().retain(|_, at| at.elapsed() < ENDING);

        let mut rows = self.rows.borrow_mut();
        rows.retain(|key, row| {
            let keep = list.iter().any(|entry| &entry.key == key);
            if !keep {
                self.list.remove(&row.row);
            }
            keep
        });
        for entry in &list {
            if !rows.contains_key(&entry.key) {
                let row = self.new_row(entry);
                self.list.append(&row.row);
                rows.insert(entry.key.clone(), row);
            }
        }
        drop(rows);
        self.entries
            .replace(list.into_iter().map(|entry| (entry.key.clone(), entry)).collect());
        self.show_amounts();
        self.list.invalidate_sort();
        self.filter();
        self.list.invalidate_headers();
    }

    fn app_name(&self, app: &str) -> (String, Option<gio::Icon>) {
        self.apps
            .borrow_mut()
            .entry(app.to_string())
            .or_insert_with(|| match gio::DesktopAppInfo::new(&format!("{app}.desktop")) {
                Some(info) => (info.name().to_string(), info.icon()),
                None => (app.to_string(), None),
            })
            .clone()
    }

    fn new_row(self: &Rc<Self>, entry: &Entry) -> Row {
        let line = gtk::Box::builder()
            .spacing(GAP)
            .margin_start(MARGIN)
            .margin_end(MARGIN)
            .height_request(ROW_HEIGHT)
            .build();
        let expander = entry.app.as_ref().map(|app| {
            let expander = gtk::Button::builder()
                .icon_name("pan-end-symbolic")
                .valign(gtk::Align::Center)
                .css_classes(["flat", "tm-expander"])
                .build();
            let key = entry.key.clone();
            expander.connect_clicked(glib::clone!(
                #[weak(rename_to = tasks)]
                self,
                move |expander| {
                    let open = {
                        let mut expanded = tasks.expanded.borrow_mut();
                        if !expanded.remove(&key) {
                            expanded.insert(key.clone());
                        }
                        expanded.contains(&key)
                    };
                    expander.set_icon_name(if open {
                        "pan-down-symbolic"
                    } else {
                        "pan-end-symbolic"
                    });
                    tasks.filter();
                }
            ));
            line.append(&expander);
            let icon = gtk::Image::builder().pixel_size(16).build();
            match self.app_name(app).1 {
                Some(gicon) => icon.set_from_gicon(&gicon),
                None => icon.set_icon_name(Some("application-x-executable-symbolic")),
            }
            line.append(&icon);
            expander
        });
        if expander.is_none() {
            let dot = dot();
            // Under the applications' icons, and an application's own processes a step in.
            dot.set_margin_start((16 + GAP) * if entry.parent.is_some() { 2 } else { 1 });
            line.append(&dot);
        }
        let name = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        line.append(&name);
        let (amounts, cells) = Self::amounts_area();
        line.append(&amounts);
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .transition_duration(160)
            .reveal_child(true)
            .child(&line)
            .build();
        let row = gtk::ListBoxRow::builder()
            .name(entry.key.as_str())
            .child(&revealer)
            .build();
        Row {
            row,
            revealer,
            line,
            expander,
            name,
            stuck: OnceCell::new(),
            amounts,
            cells,
        }
    }

    /// A row's amounts, drawn in one area: each a figure in its column over a bar as long
    /// as its share.
    fn amounts_area() -> (gtk::DrawingArea, Rc<RefCell<[Amount; RESOURCES.len()]>>) {
        let cells: Rc<RefCell<[Amount; RESOURCES.len()]>> = Rc::default();
        let amounts = gtk::DrawingArea::builder()
            .content_width(RESOURCES.len() as i32 * (COLUMN_WIDTH + GAP) - GAP)
            .build();
        amounts.set_draw_func(glib::clone!(
            #[strong]
            cells,
            move |amounts, cr, _, height| {
                let ink = amounts.color();
                let (red, green, blue) = (ink.red().into(), ink.green().into(), ink.blue().into());
                let layout = amounts.create_pango_layout(None);
                // Figures as wide as each other, so that the amounts stand in columns.
                let figures = gtk::pango::AttrList::new();
                figures.insert(gtk::pango::AttrFontFeatures::new("tnum"));
                layout.set_attributes(Some(&figures));
                for (index, cell) in cells.borrow().iter().enumerate() {
                    let (left, wide) = (f64::from(index as i32 * (COLUMN_WIDTH + GAP)), f64::from(COLUMN_WIDTH));
                    if wide * cell.shown >= 1.0 {
                        cr.set_source_rgba(red, green, blue, ink.alpha() as f64 * 0.18);
                        // 2px clear above and below, so that the bars of rows next to each other stay apart.
                        cr.rectangle(left, 2.0, wide * cell.shown, height as f64 - 4.0);
                        // A failed fill leaves the bar out, with nothing better to show.
                        let _ = cr.fill();
                    }
                    layout.set_text(&cell.text);
                    let (text_wide, text_high) = layout.pixel_size();
                    cr.set_source_rgba(red, green, blue, ink.alpha().into());
                    cr.move_to(
                        left + wide - f64::from(CELL_INSET + text_wide),
                        f64::from(height - text_high) / 2.0,
                    );
                    pangocairo::functions::show_layout(cr, &layout);
                }
            }
        ));
        (amounts, cells)
    }

    /// 沒有回應 and 強制結束 on the row of an application that does not answer, made when
    /// one first does not.
    fn show_stuck(self: &Rc<Self>, row: &Row, key: &str, stuck: bool, with_button: bool) {
        if !stuck && row.stuck.get().is_none() {
            return;
        }
        let (tag, force) = row.stuck.get_or_init(|| {
            let tag = gtk::Label::builder()
                .label("沒有回應")
                .valign(gtk::Align::Center)
                .css_classes(["caption", "error"])
                .build();
            let force = gtk::Button::builder()
                .label("強制結束")
                .valign(gtk::Align::Center)
                .css_classes(["destructive-action"])
                .build();
            let key = key.to_string();
            force.connect_clicked(glib::clone!(
                #[weak(rename_to = tasks)]
                self,
                move |_| {
                    let entry = tasks.entries.borrow().get(&key).cloned();
                    if let Some(entry) = entry {
                        tasks.ask_force_quit(entry);
                    }
                }
            ));
            row.line.insert_child_after(&tag, Some(&row.name));
            row.line.insert_child_after(&force, Some(&tag));
            (tag, force)
        });
        tag.set_visible(stuck);
        force.set_visible(stuck && with_button);
    }

    /// Each row's name, amounts and bars, from the entries.
    fn show_amounts(self: &Rc<Self>) {
        let entries = self.entries.borrow();
        let sort = self.sort.get();
        let longest = entries
            .values()
            .map(|entry| entry.amount(sort))
            .fold(0.0, f64::max);
        let info_shown = self.split.shows_sidebar();
        let moving = self
            .tween
            .get()
            .is_some_and(|tween| tween.state() == adw::AnimationState::Playing);
        let ended = self.ended.borrow();
        for (key, row) in self.rows.borrow().iter() {
            let Some(entry) = entries.get(key) else { continue };
            let count = entry.pids.len();
            if entry.app.is_some() && count > 1 {
                row.name.set_label(&format!("{}（{count}）", entry.name));
            } else {
                row.name.set_label(&entry.name);
            }
            if let Some(expander) = &row.expander {
                expander.set_child_visible(count > 1);
            }
            self.show_stuck(row, key, !entry.responsive, !info_shown);
            let hidden = ended.contains_key(key)
                || entry
                    .parent
                    .as_ref()
                    .is_some_and(|parent| ended.contains_key(parent));
            row.revealer.set_reveal_child(!hidden);
            let mut changed = false;
            for (resource, cell) in RESOURCES.iter().zip(row.cells.borrow_mut().iter_mut()) {
                let text = amount_text(*resource, entry.amount(*resource));
                changed |= cell.text != text;
                cell.text = text;
                cell.to = if *resource == sort && longest > 0.0 {
                    entry.amount(*resource) / longest
                } else {
                    0.0
                };
                if !moving {
                    changed |= cell.shown != cell.to;
                    cell.shown = cell.to;
                }
            }
            if changed {
                row.amounts.queue_draw();
            }
        }
    }

    /// The bars `progress` of the way from the resource they showed to the one they show.
    fn move_bars(&self, progress: f64) {
        for row in self.rows.borrow().values() {
            for cell in row.cells.borrow_mut().iter_mut() {
                cell.shown = cell.from + (cell.to - cell.from) * progress;
            }
            row.amounts.queue_draw();
        }
    }

    /// The column the table is sorted by, and the order and bars that follow from it.
    fn show_sort(self: &Rc<Self>) {
        let sort = self.sort.get();
        for ((resource, label), title) in RESOURCES.iter().zip(&self.columns).zip(["CPU", "記憶體", "磁碟"])
        {
            if *resource == sort {
                label.set_label(&format!("{title} ▾"));
                label.remove_css_class("dim-label");
            } else {
                label.set_label(title);
                label.add_css_class("dim-label");
            }
        }
        let list: Vec<Entry> = self.entries.borrow().values().cloned().collect();
        self.ranks.replace(ranks(&list, sort));
        for row in self.rows.borrow().values() {
            for cell in row.cells.borrow_mut().iter_mut() {
                cell.from = cell.shown;
            }
        }
        let tween = self.tween.get();
        if let Some(tween) = tween {
            tween.reset();
        }
        self.show_amounts();
        if let Some(tween) = tween {
            tween.play();
        }
        self.list.invalidate_sort();
        self.list.invalidate_headers();
    }
    /// Whether a row is in the table: an application's processes when it is open, and with
    /// a search, the rows whose names have it.
    fn shows(&self, key: &str) -> bool {
        let entries = self.entries.borrow();
        let Some(entry) = entries.get(key) else {
            return false;
        };
        let query = self.search.text().trim().to_lowercase();
        if query.is_empty() {
            return entry
                .parent
                .as_ref()
                .is_none_or(|parent| self.expanded.borrow().contains(parent));
        }
        let matches = |entry: &Entry| entry.name.to_lowercase().contains(&query);
        matches(entry)
            || (entry.app.is_some()
                && entries
                    .values()
                    .any(|child| child.parent.as_deref() == Some(key) && matches(child)))
    }

    /// Shows only the rows `shows` keeps, and lets go of a selected row that is now
    /// hidden, so that 結束 never ends what cannot be seen.
    fn filter(&self) {
        self.list.invalidate_filter();
        if self.selected().is_some_and(|key| !self.shows(&key)) {
            self.list.unselect_all();
        }
    }

    fn selected(&self) -> Option<String> {
        self.list
            .selected_row()
            .map(|row| row.widget_name().to_string())
            .filter(|key| self.entries.borrow().contains_key(key))
    }

    /// What 結束 and 強制結束 act on: the row selected on the page that shows, a process
    /// of 詳細資料 as a row of one process.
    fn target(&self) -> Option<Entry> {
        match self.page() {
            Page::Processes => self.selected().and_then(|key| self.entries.borrow().get(&key).cloned()),
            Page::Details => self.details.get()?.table.selected(|detail| Entry {
                key: format!("pid:{}", detail.pid),
                name: detail.name.clone(),
                app: None,
                parent: None,
                main: detail.pid,
                pids: vec![detail.pid],
                responsive: true,
                cpu: detail.cpu,
                memory: detail.memory.unwrap_or(0),
                disk: detail.disk,
            }),
            _ => None,
        }
    }

    /// The actions, for what is selected on the page that shows; and the information pane,
    /// while it is open.
    fn show_selection(&self) {
        let target = self.target();
        self.enable_actions(self.page(), target.is_some());
        // What the pane tells is read from each of the processes, which is not worth doing
        // every second for a pane that is closed.
        if !self.split.shows_sidebar() {
            return;
        }
        let Some(entry) = target else {
            self.info.icon.set_visible(false);
            self.info.name.set_label("未選取");
            for (title, value) in &self.info.facts {
                title.set_visible(false);
                value.set_visible(false);
            }
            return;
        };
        match entry.app.as_deref().and_then(|app| self.app_name(app).1) {
            Some(icon) => self.info.icon.set_from_gicon(&icon),
            None => self
                .info
                .icon
                .set_icon_name(Some("application-x-executable-symbolic")),
        }
        self.info.icon.set_visible(true);
        self.info.name.set_label(&entry.name);
        let readings = self.procs.borrow();
        let of = |pid: i32| readings.last.iter().find(|proc| proc.pid == pid);
        let main = of(entry.main);
        let threads: u32 = entry
            .pids
            .iter()
            .filter_map(|pid| of(*pid))
            .map(|proc| proc.threads)
            .sum();
        let started = main.and_then(|main| {
            let boot = self.before.borrow().0.boot + main.started / self.clock_ticks.max(1);
            glib::DateTime::from_unix_local(boot as i64)
                .ok()?
                .format("%-m月%-d日 %H:%M")
                .ok()
        });
        let (mut files, sockets): (Vec<String>, Vec<u64>) =
            entry.pids.iter().map(|pid| proc::open_files(*pid)).fold(
                (Vec::new(), Vec::new()),
                |(mut files, mut sockets), (more, others)| {
                    files.extend(more);
                    sockets.extend(others);
                    (files, sockets)
                },
            );
        files.sort();
        files.dedup();
        let listening = if sockets.is_empty() {
            HashMap::new()
        } else {
            proc::listening_ports()
        };
        let mut ports: Vec<&String> = sockets.iter().filter_map(|inode| listening.get(inode)).collect();
        ports.sort();
        ports.dedup();
        let ports: Vec<&str> = ports.into_iter().map(String::as_str).collect();
        let path = std::fs::read_link(format!("/proc/{}/exe", entry.main))
            .ok()
            .map(|path| path.display().to_string());
        let values = [
            Some(entry.main.to_string()),
            (entry.pids.len() > 1).then(|| entry.pids.len().to_string()),
            Some(threads.to_string()),
            main.and_then(|main| proc::user_name(main.uid)),
            started.map(|started| started.to_string()),
            path,
            proc::command_line(entry.main),
            (!ports.is_empty()).then(|| ports.join("、")),
            (!files.is_empty()).then(|| {
                let mut shown = files[..files.len().min(FILES_SHOWN)].join("\n");
                if files.len() > FILES_SHOWN {
                    shown.push_str(&format!("\n另 {} 個", files.len() - FILES_SHOWN));
                }
                shown
            }),
        ];
        for ((title, label), value) in self.info.facts.iter().zip(values) {
            title.set_visible(value.is_some());
            label.set_visible(value.is_some());
            label.set_label(value.as_deref().unwrap_or_default());
        }
    }

    /// Enables the actions that have something to act on: the process chosen, `targeted`,
    /// or on 服務 the service chosen, whose verb the 結束 button then reads.
    fn enable_actions(&self, page: Page, targeted: bool) {
        let service = page == Page::Services && self.services.get().is_some_and(|services| services.has_selection());
        if page == Page::Services {
            self.end.set_label(self.services.get().map_or("停止", |services| services.verb().1));
        }
        for (name, enabled) in [
            ("end", targeted || service),
            ("force-quit", targeted),
            ("info", matches!(page, Page::Processes | Page::Details)),
            ("start", service),
            ("restart", service),
        ] {
            if let Some(action) = self
                .window
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_enabled(enabled);
            }
        }
    }

    /// 結束, and on 服務, where the button reads 停止 or 啟動, stopping or starting the
    /// selected service.
    fn end_selected(self: &Rc<Self>) {
        if self.page() == Page::Services {
            if let Some(services) = self.services.get() {
                let (verb, named) = services.verb();
                services.run(verb, named);
            }
            return;
        }
        let Some(entry) = self.target() else { return };
        let quitting = entry
            .app
            .as_ref()
            .is_some_and(|app| ipc::msg(&format!("quit-app {app}")).is_some());
        if quitting || self.signal(&entry, libc::SIGTERM) {
            self.collapse(&entry);
        }
    }

    fn ask_force_quit(self: &Rc<Self>, entry: Entry) {
        /// When `pid` started, read as `proc` reads it.
        fn start_of(pid: i32) -> Option<u64> {
            let stat = proc::read_lossy(format!("/proc/{pid}/stat"))?;
            let (_, fields) = proc::parse_stat(&stat)?;
            fields.get(19)?.parse().ok()
        }
        // When each process started, as last read: one that ends while the question is open
        // may leave its number to another, which is then left alone.
        let started: Vec<(i32, u64)> = {
            let readings = self.procs.borrow();
            readings
                .last
                .iter()
                .filter(|proc| entry.pids.contains(&proc.pid))
                .map(|proc| (proc.pid, proc.started))
                .collect()
        };
        alert::confirm(
            &self.window,
            &format!("強制結束「{}」？", entry.name),
            Some("未儲存的變更會遺失。"),
            "強制結束",
            glib::clone!(
                #[weak(rename_to = tasks)]
                self,
                move || {
                    let killed = entry
                        .app
                        .as_ref()
                        .is_some_and(|app| ipc::msg(&format!("force-quit-app {app}")).is_some());
                    let same = Entry {
                        pids: started
                            .iter()
                            .filter(|(pid, at)| start_of(*pid) == Some(*at))
                            .map(|(pid, _)| *pid)
                            .collect(),
                        ..entry.clone()
                    };
                    if killed || tasks.signal(&same, libc::SIGKILL) {
                        tasks.collapse(&entry);
                    }
                }
            ),
        );
    }

    /// Sends each of an entry's processes `signal`; false, with an alert, if one could not
    /// be sent.
    fn signal(&self, entry: &Entry, signal: i32) -> bool {
        for pid in &entry.pids {
            // SAFETY: kill has no preconditions; a pid that has gone only fails.
            if unsafe { libc::kill(*pid, signal) } == -1 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::ESRCH) {
                    alert::notice(
                        &self.window,
                        &format!("無法結束「{}」", entry.name),
                        Some(&err.to_string()),
                    );
                    return false;
                }
            }
        }
        true
    }

    /// Folds an ended row away, and takes what it used off the meters, before the next
    /// reading shows it gone.
    fn collapse(self: &Rc<Self>, entry: &Entry) {
        self.ended.borrow_mut().insert(entry.key.clone(), Instant::now());
        self.list.unselect_all();
        // Left on the list, the focus would select the next row it lands on, which Delete
        // would then end.
        GtkWindowExt::set_focus(&self.window, gtk::Widget::NONE);
        let memory_total = self.before.borrow().0.memory_total.max(1) as f64;
        self.meters[0].drop_by(entry.cpu);
        self.meters[1].drop_by(entry.memory as f64 / memory_total * 100.0);
        self.meters[2].drop_by(entry.disk);
        self.show_amounts();
    }
}

/// Delete ends what is selected in the list it is on.
fn end_on_delete() -> gtk::ShortcutController {
    let keys = gtk::ShortcutController::new();
    keys.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Delete"),
        Some(gtk::NamedAction::new("win.end")),
    ));
    keys
}

/// What stands for a process with no icon of its own: a small ring.
fn dot() -> gtk::DrawingArea {
    let dot = gtk::DrawingArea::builder()
        .content_width(16)
        .content_height(16)
        .valign(gtk::Align::Center)
        .css_classes(["dim-label"])
        .build();
    dot.set_draw_func(|dot, cr, width, height| {
        let ink = dot.color();
        cr.set_source_rgba(
            ink.red().into(),
            ink.green().into(),
            ink.blue().into(),
            ink.alpha().into(),
        );
        cr.set_line_width(1.0);
        cr.arc(
            width as f64 / 2.0,
            height as f64 / 2.0,
            2.5,
            0.0,
            std::f64::consts::TAU,
        );
        // A failed stroke leaves the ring out, with nothing better to show.
        let _ = cr.stroke();
    });
    dot
}

/// The ⋯ menu of the pages of processes, and with 結束 first, the menu of a row.
fn menu(with_end: bool) -> gio::Menu {
    let menu = gio::Menu::new();
    if with_end {
        menu.append(Some("結束"), Some("win.end"));
    }
    menu.append(Some("強制結束"), Some("win.force-quit"));
    menu.append(Some("顯示資訊"), Some("win.info"));
    menu
}

/// The ⋯ menu of 服務, where the button beside it stops the selected service.
fn services_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    menu.append(Some("啟動"), Some("win.start"));
    menu.append(Some("重新啟動"), Some("win.restart"));
    menu
}

/// What the theme's own classes do not say: the room in a meter, which holds more than a
/// button's label; the arrow that opens an application's processes, smaller than a button;
/// and rows and facts that start at their page's margin.
const CSS: &str = "
.tm-meter { padding: 8px 12px; }
.tm-expander { min-width: 16px; min-height: 16px; padding: 0; }
.tm-list > row { padding: 0; }
.tm-facts > flowboxchild { padding: 0; }
";

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(CSS);
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });
    app.connect_activate(|app| match app.active_window() {
        Some(window) => window.present(),
        None => {
            Tasks::open(app);
        }
    });
    // What starting read in and nothing runs again goes back to the system, as does what gathers.
    glib::timeout_add_seconds_local(30, || {
        rest::hand_back();
        glib::ControlFlow::Continue
    });
    app.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: i32, ppid: i32, uid: u32, ticks: u64, memory: Option<u64>) -> Proc {
        Proc {
            pid,
            ppid,
            uid,
            name: format!("p{pid}"),
            state: 'S',
            ticks,
            started: 7,
            threads: 1,
            memory,
            io: Some(ticks * 10),
        }
    }

    #[test]
    fn uptime_is_told_in_days_hours_or_minutes() {
        assert_eq!(uptime_text(59), "已開機 0 分鐘");
        assert_eq!(uptime_text(3 * 3_600 + 12 * 60), "已開機 3 小時 12 分鐘");
        assert_eq!(uptime_text(4 * 86_400 + 3 * 3_600 + 59), "已開機 4 天 3 小時");
    }

    #[test]
    fn windows_are_read_from_the_compositor() {
        assert_eq!(
            parse_windows("41\tfirefox\t1\n52\tgedit\t0\nbad\n"),
            [
                TaskWindow {
                    pid: 41,
                    app: "firefox".into(),
                    responsive: true
                },
                TaskWindow {
                    pid: 52,
                    app: "gedit".into(),
                    responsive: false
                },
            ]
        );
    }

    #[test]
    fn processes_are_grouped_under_their_application() {
        let before: HashMap<i32, Proc> = [
            proc(41, 1, 1000, 0, Some(1)),
            proc(42, 41, 1000, 0, Some(1)),
            proc(60, 1, 1000, 0, Some(1)),
        ]
        .into_iter()
        .map(|proc| (proc.pid, proc))
        .collect();
        let now = [
            proc(41, 1, 1000, 30, Some(100)),
            proc(42, 41, 1000, 10, Some(50)),
            proc(52, 1, 1000, 0, Some(10)),
            proc(60, 1, 1000, 20, Some(5)),
            // A kernel thread, and someone else's process.
            proc(2, 0, 0, 0, None),
            proc(70, 1, 0, 0, Some(5)),
        ];
        let windows = parse_windows("41\tfirefox\t1\n52\tgedit\t0\n");
        let list = entries(&now, &before, 200.0, 1.0, &windows, 1000);
        let keys: Vec<&str> = list.iter().map(|entry| entry.key.as_str()).collect();
        assert_eq!(keys, ["app:firefox", "app:gedit", "pid:41", "pid:42", "pid:60"]);
        let firefox = &list[0];
        assert_eq!(
            (firefox.pids.len(), firefox.cpu, firefox.memory, firefox.disk),
            (2, 20.0, 150, 400.0)
        );
        assert!(!list[1].responsive);
        assert_eq!(list[2].parent.as_deref(), Some("app:firefox"));
        assert_eq!(list[4].cpu, 10.0);

        let order = ranks(&list, Resource::Memory);
        let mut sorted = keys.clone();
        sorted.sort_by_key(|key| order[*key]);
        assert_eq!(sorted, ["app:firefox", "pid:41", "pid:42", "app:gedit", "pid:60"]);
    }
}
