//! The kinds of value a setting takes, as the file spells them.

use super::*;

/// The ways the applications can be shown.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum AppsView {
    /// In the overview, under the desktops' bar, as GNOME does.
    #[default]
    Overview,
    /// Full screen pages of icons, as the Mac's Launchpad.
    Launchpad,
    /// Grouped by kind on one long page.
    Shelf,
    /// A list of kinds beside the icons of the one chosen.
    Sidebar,
}

/// Which displays show the desktop, and how, as Windows' four choices.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Projection {
    #[default]
    Extend,
    Duplicate,
    MainOnly,
    SecondOnly,
}

impl Projection {
    pub const ALL: [Projection; 4] = [Projection::MainOnly, Projection::Duplicate, Projection::Extend, Projection::SecondOnly];
}

/// A quarter turn of the picture, written as its degrees: 0, 90, 180 or 270.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(try_from = "u16", into = "u16")]
pub struct Rotation(u16);

pub(super) const QUARTER_TURN: u16 = 90;
pub(super) const FULL_TURN: u16 = 360;

impl TryFrom<u16> for Rotation {
    type Error = String;

    fn try_from(degrees: u16) -> Result<Self, String> {
        (degrees.is_multiple_of(QUARTER_TURN) && degrees < FULL_TURN)
            .then_some(Rotation(degrees))
            .ok_or_else(|| format!("{degrees} is not 0, 90, 180 or 270"))
    }
}

impl From<Rotation> for u16 {
    fn from(rotation: Rotation) -> u16 {
        rotation.0
    }
}

impl Rotation {
    /// The output transform that turns the picture this far clockwise; Wayland's turn the
    /// other way.
    pub fn transform(self) -> smithay::utils::Transform {
        use smithay::utils::Transform;
        match self.0 {
            90 => Transform::_270,
            180 => Transform::_180,
            270 => Transform::_90,
            _ => Transform::Normal,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum NightShift {
    Off,
    On,
    /// From the sun's setting to its rising where the time zone is.
    Sunset,
    Scheduled,
}

/// A time of day, in minutes since midnight, written as `HH:MM`.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(try_from = "String", into = "String")]
pub struct TimeOfDay(pub u16);

impl TryFrom<String> for TimeOfDay {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let parsed = text.split_once(':').and_then(|(hours, minutes)| {
            let (hours, minutes) = (hours.parse::<u16>().ok()?, minutes.parse::<u16>().ok()?);
            (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
        });
        parsed.map(TimeOfDay).ok_or_else(|| format!("{text:?} is not a time as HH:MM"))
    }
}

impl From<TimeOfDay> for String {
    fn from(time: TimeOfDay) -> String {
        format!("{:02}:{:02}", time.0 / 60, time.0 % 60)
    }
}

/// How the hover panel shows a file: all it holds, as the Mac's FinderHover, or its kind,
/// size and date alone, as Windows' tooltip.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum HoverStyle {
    #[default]
    Full,
    Tooltip,
}

/// One thing a reading shows in the menu bar, with its options; which of them a kind uses is
/// as GNOME-Stats has them.
#[derive(Debug, Deserialize, Serialize, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct StatsWidget {
    pub kind: StatsWidgetKind,
    /// The reading's name beside it.
    pub label: bool,
    pub color: StatsColor,
    /// What a chart is drawn on.
    pub frame: StatsFrame,
    /// A line chart's value over it.
    pub value: bool,
    /// How many readings a chart shows.
    pub history: u32,
    /// How a chart of two speeds scales them to their peak.
    pub scale: StatsScale,
    /// Two speeds the other way round; the memory's free in place of its use.
    pub reverse: bool,
    /// Speeds and the sensors' readings on two rows or one.
    pub rows: StatsRows,
    /// What tells two speeds apart.
    pub symbols: StatsSymbols,
    /// A text widget's text, filled in as `stats_text` is.
    pub text: String,
}

impl Default for StatsWidget {
    fn default() -> Self {
        Self {
            kind: StatsWidgetKind::Mini,
            label: true,
            color: StatsColor::Alert,
            frame: StatsFrame::Box,
            value: false,
            history: 24,
            scale: StatsScale::Linear,
            reverse: false,
            rows: StatsRows::Two,
            symbols: StatsSymbols::Arrows,
            text: String::new(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum StatsWidgetKind {
    /// The reading's name alone.
    Label,
    /// Its value as a number.
    #[default]
    Mini,
    /// Its last readings as a line; the disk's and the network's two speeds as two.
    LineChart,
    /// Its value as a bar; the network's two speeds as two.
    BarChart,
    /// The CPU's use, a bar a core.
    Cores,
    /// Its parts as a filled donut: the CPU's by the kernel and by programs, the memory's in
    /// use and cached.
    PieChart,
    /// Its value as a half circle with a needle.
    Tachometer,
    /// Its value as a ring.
    Ring,
    /// The memory's or the disk's use over its size.
    Memory,
    /// The network's or the disk's two speeds as numbers.
    Speed,
    /// Two speeds as two lines.
    NetworkChart,
    /// The sensors' readings `stats_sensors_shown` names.
    Sensors,
    /// Text with the readings in it.
    Text,
    /// A dot: the memory's pressure, the network connected.
    State,
    /// The reading's icon.
    Icon,
}

/// Ink, yellow and red past 80% and 90% as the bar's other readings; or ink alone.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum StatsColor {
    #[default]
    Alert,
    Mono,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum StatsFrame {
    None,
    /// A faint fill.
    #[default]
    Box,
    /// A faint outline.
    Frame,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum StatsScale {
    #[default]
    Linear,
    Square,
    Cube,
    Log,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum StatsRows {
    One,
    #[default]
    Two,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum StatsSymbols {
    #[default]
    Arrows,
    Dots,
    Letters,
    None,
}

/// What the clock's place in the bar looks like.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ClockStyle {
    /// As the bar's other items are, lit only when its panel is open.
    #[default]
    Plain,
    /// On a well of its own.
    Opaque,
    /// Drawn round with a line.
    Outline,
}

/// How Nekoland's look draws window buttons; the traffic lights' colours are those of
/// data/themes/gtk/window-buttons-soft.css and window-buttons-standard.css.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum WindowButtons {
    /// Glyphs on circles of the button fill.
    #[default]
    Plain,
    /// Traffic lights at half the Mac's saturation.
    Soft,
    /// Traffic lights in the Mac's colours.
    Standard,
}

/// What marks a day that has events, in the clock's panel.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum EventDots {
    None,
    /// One dot, in the text's colour.
    Neutral,
    /// One dot, in the colour of the calendar of the day's first event.
    #[default]
    Highlighted,
    /// A dot for each calendar that has events that day, up to three.
    Multiple,
}

/// How many fingers a touchpad gesture takes, or whether it is off.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Fingers {
    Off,
    Three,
    Four,
}

impl Fingers {
    pub fn takes(self, fingers: u32) -> bool {
        matches!((self, fingers), (Self::Three, 3) | (Self::Four, 4))
    }
}

impl Config {
    /// Whether `gesture`'s swipe is of `fingers`: one of three takes four while three drag.
    pub fn swipe_takes(&self, gesture: Fingers, fingers: u32) -> bool {
        match gesture {
            Fingers::Three if self.three_finger_drag => fingers == 4,
            _ => gesture.takes(fingers),
        }
    }
}

/// What pointing into a corner of a display does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HotCornerAction {
    #[default]
    None,
    /// The windows spread apart, as Super does.
    Overview,
    Apps,
    Lock,
}

impl HotCornerAction {
    fn parse(text: &str) -> Option<Self> {
        match text.to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "overview" => Some(Self::Overview),
            "apps" => Some(Self::Apps),
            "lock" => Some(Self::Lock),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Overview => "overview",
            Self::Apps => "apps",
            Self::Lock => "lock",
        }
    }
}

/// Modifier keys that must be held when pointing into a hot corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HotCornerModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
}

impl HotCornerModifiers {
    pub fn is_empty(self) -> bool {
        !(self.ctrl || self.alt || self.shift || self.logo)
    }

    /// Whether `held` satisfies this corner's modifier requirement: when none are required,
    /// any modifier state matches; otherwise the held modifiers must match exactly.
    pub fn matches(self, held: smithay::input::keyboard::ModifiersState) -> bool {
        if self.is_empty() {
            return true;
        }
        held.ctrl == self.ctrl
            && held.alt == self.alt
            && held.shift == self.shift
            && held.logo == self.logo
    }
}

/// What pointing into a corner of a display does, optionally only while modifier keys are held,
/// written as `none`, `overview`, `Super+overview` or `Ctrl+Alt+lock`.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(try_from = "String", into = "String")]
pub struct HotCorner {
    pub action: HotCornerAction,
    pub modifiers: HotCornerModifiers,
}

impl HotCorner {
    pub const NONE: Self = Self {
        action: HotCornerAction::None,
        modifiers: HotCornerModifiers {
            ctrl: false,
            alt: false,
            shift: false,
            logo: false,
        },
    };
}

impl TryFrom<String> for HotCorner {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let tokens: Vec<&str> = text.split('+').map(str::trim).collect();
        let Some((last, prefix)) = tokens.split_last() else {
            return Err(format!("{text:?} is not a hot corner action"));
        };
        let action = HotCornerAction::parse(last)
            .ok_or_else(|| format!("{text:?} is not a hot corner action (none, overview, apps or lock)"))?;
        let mut modifiers = HotCornerModifiers::default();
        for token in prefix {
            match token.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => modifiers.ctrl = true,
                "alt" | "option" => modifiers.alt = true,
                "shift" => modifiers.shift = true,
                "super" | "win" | "cmd" | "command" | "logo" | "meta" => modifiers.logo = true,
                _ => return Err(format!("{token:?} in {text:?} is not a modifier (Super, Ctrl, Alt or Shift)")),
            }
        }
        if action == HotCornerAction::None {
            return Ok(Self::NONE);
        }
        Ok(Self { action, modifiers })
    }
}

impl From<HotCorner> for String {
    fn from(corner: HotCorner) -> String {
        if corner.action == HotCornerAction::None {
            return "none".into();
        }
        let mut parts: Vec<&str> = [
            (corner.modifiers.logo, "Super"),
            (corner.modifiers.ctrl, "Ctrl"),
            (corner.modifiers.alt, "Alt"),
            (corner.modifiers.shift, "Shift"),
        ]
        .into_iter()
        .filter_map(|(on, name)| on.then_some(name))
        .collect();
        parts.push(corner.action.name());
        parts.join("+")
    }
}

/// What the power button or closing the lid does.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum PowerAction {
    Sleep,
    /// Asks first, as the menu's 關機⋯ does.
    ShutDown,
    Lock,
    Ignore,
}

/// When Low Power Mode is on, as the Mac offers it.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum LowPowerMode {
    Never,
    Always,
    /// Only while running on the battery.
    Battery,
    /// Only on the power adapter.
    Adapter,
}

/// How far the battery charges, as the Mac's Optimized Battery Charging and the 80% limit.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Charging {
    Full,
    /// Held at 80% on the adapter until a little before it is usually pulled.
    Optimized,
    /// Never past 80%.
    Limit,
}

impl LowPowerMode {
    /// Whether it is on, on the adapter or not.
    pub fn on(self, adapter: bool) -> bool {
        match self {
            Self::Never => false,
            Self::Always => true,
            Self::Battery => !adapter,
            Self::Adapter => adapter,
        }
    }
}

impl AppsView {
    /// Whether the applications are on one long page, not pages of a grid.
    pub fn is_list(self) -> bool {
        matches!(self, AppsView::Shelf | AppsView::Sidebar)
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum WallpaperMode {
    #[default]
    Fill,
    Fit,
    Center,
}

impl WallpaperMode {
    pub fn name(self) -> &'static str {
        match self {
            WallpaperMode::Fill => "fill",
            WallpaperMode::Fit => "fit",
            WallpaperMode::Center => "center",
        }
    }
}

/// A folder in the Dock, and how it shows what is in it, as the Mac's stacks do.
#[derive(Debug, Deserialize, Serialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Stack {
    /// Where the folder is; `~` stands for the home folder.
    pub path: String,
    #[serde(default)]
    pub sort: Sort,
    #[serde(default)]
    pub show: Show,
    #[serde(default)]
    pub view: View,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    Name,
    #[default]
    Added,
    Modified,
    Created,
    Kind,
}

/// What the Dock shows for the folder: the folder's own icon, or its newest items piled up.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Show {
    Folder,
    #[default]
    Stack,
}

/// The edge of the output the Dock is at.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum DockPosition {
    Left,
    #[default]
    Bottom,
    Right,
}

impl DockPosition {
    pub fn name(self) -> &'static str {
        match self {
            DockPosition::Left => "left",
            DockPosition::Bottom => "bottom",
            DockPosition::Right => "right",
        }
    }
}

/// How a window goes into the Dock: bent down into it as the Mac's Genie, or shrunk.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum MinimizeEffect {
    #[default]
    Genie,
    Scale,
}

impl MinimizeEffect {
    pub fn name(self) -> &'static str {
        match self {
            MinimizeEffect::Genie => "genie",
            MinimizeEffect::Scale => "scale",
        }
    }
}

/// How the folder's items open from the Dock.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum View {
    #[default]
    Fan,
    Grid,
    List,
    Auto,
}

impl Sort {
    pub fn name(self) -> &'static str {
        match self {
            Sort::Name => "name",
            Sort::Added => "added",
            Sort::Modified => "modified",
            Sort::Created => "created",
            Sort::Kind => "kind",
        }
    }
}

impl Show {
    pub(super) fn name(self) -> &'static str {
        match self {
            Show::Folder => "folder",
            Show::Stack => "stack",
        }
    }
}

impl View {
    pub(super) fn name(self) -> &'static str {
        match self {
            View::Fan => "fan",
            View::Grid => "grid",
            View::List => "list",
            View::Auto => "auto",
        }
    }
}

impl Stack {
    pub fn new(path: String) -> Self {
        Self {
            path,
            sort: Sort::default(),
            show: Show::default(),
            view: View::default(),
        }
    }

    /// The folder's path with `~` and `$HOME` put in.
    pub fn folder(&self) -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_default();
        let path = match self.path.strip_prefix('~') {
            Some(rest) => format!("{home}{rest}"),
            None => self.path.replace("$HOME", &home),
        };
        PathBuf::from(path)
    }
}
