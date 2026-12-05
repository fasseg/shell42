//! shell42 configuration: `$XDG_CONFIG_HOME/shell42/config.toml`.
//!
//! Every field has a default, so a missing file or section means "as shipped". Unknown keys are
//! ignored (a newer config must not break an older binary).

mod color;
pub mod edit;
pub mod migrate;
mod watch;

pub use color::Color;
pub use watch::{Watcher, watch};

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("{path}: {source}")]
    Parse { path: PathBuf, source: Box<toml::de::Error> },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub theme: Theme,
    pub bar: Bar,
    pub clock: Clock,
    pub cpu: Cpu,
    pub temperature: Temperature,
    pub battery: BatteryCfg,
    pub claude: Claude,
    pub volume: Volume,
    pub power: Power,
    pub commands: Commands,
    pub osd: Osd,
    pub launcher: Launcher,
    pub clipboard: Clipboard,
    pub pass: Pass,
    pub notifications: Notifications,
    pub switcher: Switcher,
    pub overview: Overview,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Switcher {
    /// Most recently used order (else by workspace id).
    pub mru: bool,
    pub card_min: u32,
    pub card_max: u32,
    /// Side card tilt in degrees.
    pub angle: f32,
    pub side_scale: f32,
    pub anim_ms: u64,
    /// Switch anyway if Alt is never released.
    pub timeout_s: u64,
}

impl Default for Switcher {
    fn default() -> Self {
        Self { mru: true, card_min: 324, card_max: 648, angle: 35.0, side_scale: 0.85, anim_ms: 350, timeout_s: 5 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overview {
    pub columns: usize,
    pub gap: u32,
    /// Image path, `auto` (hyprpaper.conf) or empty for none.
    pub wallpaper: String,
}

impl Default for Overview {
    fn default() -> Self {
        Self { columns: 4, gap: 24, wallpaper: "auto".into() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    TopRight,
    TopLeft,
    BottomRight,
    BottomLeft,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notifications {
    pub position: Corner,
    pub width: u32,
    pub max_visible: usize,
    /// Used when the sender asks for the server default (-1).
    pub default_timeout_ms: u64,
    /// Entries kept in the center (and on disk).
    pub history: usize,
    /// Do not disturb: only critical notifications pop up.
    pub dnd: bool,
}

impl Default for Notifications {
    fn default() -> Self {
        Self { position: Corner::TopRight, width: 380, max_visible: 5, default_timeout_ms: 5000, history: 100, dnd: false }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Osd {
    pub timeout_ms: u64,
    /// Distance from the bottom edge as a fraction of the output height.
    pub offset: f32,
    /// Which changes pop an OSD: `volume`, `mic`, `brightness`, `capslock`.
    pub kinds: Vec<String>,
}

impl Default for Osd {
    fn default() -> Self {
        Self { timeout_ms: 1000, offset: 0.2, kinds: ["volume", "mic", "brightness", "capslock"].map(String::from).to_vec() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Launcher {
    pub width: u32,
    pub max_results: usize,
    pub show_actions: bool,
    /// Desktop ids pinned to the top of the empty query.
    pub favorites: Vec<String>,
}

impl Default for Launcher {
    fn default() -> Self {
        Self { width: 600, max_results: 10, show_actions: true, favorites: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clipboard {
    pub max_items: usize,
}

impl Default for Clipboard {
    fn default() -> Self {
        Self { max_items: 200 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pass {
    /// Empty = `$PASSWORD_STORE_DIR` or `~/.password-store`.
    pub store: String,
    /// Wait after the picker closes so focus is back on the target window.
    pub type_delay_ms: u64,
}

impl Default for Pass {
    fn default() -> Self {
        Self { store: String::new(), type_delay_ms: 150 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Power {
    /// Screen locker command.
    pub lock: String,
    /// Idle inhibitor ("caffeine") state at startup.
    pub idle_inhibit_default: bool,
}

impl Default for Power {
    fn default() -> Self {
        Self { lock: "hyprlock".into(), idle_inhibit_default: false }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Commands {
    /// Graphical display arrangement tool (shown in the displays popup if installed).
    pub display_arrange: String,
    /// Hyprland config editor (shown in the settings popup if installed).
    pub hypr_config: String,
}

impl Default for Commands {
    fn default() -> Self {
        Self { display_arrange: "nwg-displays".into(), hypr_config: "hyprconf".into() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Volume {
    /// Percent points per scroll step on the volume pill.
    pub scroll_step: u32,
    /// Upper limit when scrolling, in percent (>100 allows boost).
    pub max: u32,
}

impl Default for Volume {
    fn default() -> Self {
        Self { scroll_step: 5, max: 100 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Claude {
    pub enabled: bool,
    pub interval_s: u64,
    /// Let Claude Code renew an expired token (`claude -p`, costs a sliver of usage).
    pub auto_refresh_token: bool,
    /// Local thresholds when the API gives no severity.
    pub warn: f64,
    pub crit: f64,
}

impl Default for Claude {
    fn default() -> Self {
        Self { enabled: true, interval_s: 120, auto_refresh_token: true, warn: 75.0, crit: 90.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BatteryCfg {
    /// Percent at or below which the bar turns yellow.
    pub warn: f64,
    /// Percent at or below which the bar turns red.
    pub crit: f64,
    /// Notify when discharging past `warn`/`crit`.
    pub notify: bool,
}

impl Default for BatteryCfg {
    fn default() -> Self {
        Self { warn: 20.0, crit: 10.0, notify: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cpu {
    /// Samples kept for the bar graph.
    pub history: usize,
    /// CPU/memory/frequency poll interval.
    pub fast_ms: u64,
    /// Temperature/throughput poll interval.
    pub slow_ms: u64,
    /// Graph width in the bar.
    pub graph_width: u32,
}

impl Default for Cpu {
    fn default() -> Self {
        Self { history: 60, fast_ms: 1000, slow_ms: 5000, graph_width: 124 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Temperature {
    /// hwmon sensor label, or "auto" (first core/tctl/tdie/package sensor).
    pub sensor: String,
    pub warn: f32,
    pub crit: f32,
}

impl Default for Temperature {
    fn default() -> Self {
        Self { sensor: "auto".into(), warn: 80.0, crit: 90.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    pub font: String,
    pub icon_font: String,
    /// Icon theme for tray/app icons; "auto" = the GTK theme.
    pub icon_theme: String,
    pub font_size: f32,
    pub terminal: String,
    pub file_manager: String,
}

impl Default for General {
    fn default() -> Self {
        Self {
            font: "Inter".into(),
            icon_font: "Symbols Nerd Font".into(),
            icon_theme: "auto".into(),
            font_size: 16.0,
            terminal: "ghostty".into(),
            file_manager: "thunar".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Theme {
    pub bg: Color,
    pub bg_dark: Color,
    pub bg_highlight: Color,
    pub fg: Color,
    pub fg_muted: Color,
    pub muted: Color,
    pub cyan: Color,
    pub blue: Color,
    pub yellow: Color,
    pub red: Color,
    pub green: Color,
    pub accent: Color,
    pub radius: f32,
    pub anim_ms: u32,
    pub popup_alpha: f32,
}

impl Default for Theme {
    fn default() -> Self {
        let c = |s: &str| Color::parse(s).expect("valid default color");
        Self {
            bg: c("#2C3947"),
            bg_dark: c("#13141e"),
            bg_highlight: c("#24283b"),
            fg: c("#c8cee0"),
            fg_muted: c("#808080"),
            muted: c("#444b6a"),
            cyan: c("#0db9d7"),
            blue: c("#7aa2f7"),
            yellow: c("#e0af68"),
            red: c("#f7768e"),
            green: c("#9ece6a"),
            accent: c("#547A95"),
            radius: 10.0,
            anim_ms: 250,
            popup_alpha: 0.95,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    Top,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bar {
    pub position: Position,
    pub height: u32,
    pub item_height: u32,
    pub spacing: u32,
    /// Output names to show a bar on; `"*"` = all.
    pub outputs: Vec<String>,
    /// Bar items in order; omitted items are hidden. The settings cog is always appended.
    pub items: Vec<String>,
    pub window_button: WindowButton,
}

impl Bar {
    pub fn on_output(&self, name: &str) -> bool {
        self.outputs.iter().any(|o| o == "*" || o == name)
    }
}

pub const DEFAULT_ITEMS: &[&str] = &[
    "app_menu", "workspace", "windows", "tray", "cpu", "temperature", "claude", "volume",
    "network", "bluetooth", "battery", "smetrics", "notifications", "idle", "clock",
    "workspace_menu", "displays", "power",
];

impl Default for Bar {
    fn default() -> Self {
        Self {
            position: Position::Bottom,
            height: 52,
            item_height: 36,
            spacing: 10,
            outputs: vec!["*".into()],
            items: DEFAULT_ITEMS.iter().map(|s| (*s).into()).collect(),
            window_button: WindowButton::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowButton {
    pub max_width: u32,
    pub min_width: u32,
}

impl Default for WindowButton {
    fn default() -> Self {
        Self { max_width: 204, min_width: 48 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clock {
    /// strftime-style format.
    pub format: String,
    pub tooltip_format: String,
    pub week_start: Weekday,
    pub week_numbers: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weekday {
    Monday,
    Sunday,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            format: "%H:%M".into(),
            tooltip_format: "%A, %-d %B %Y  %H:%M:%S".into(),
            week_start: Weekday::Monday,
            week_numbers: true,
        }
    }
}

/// `$XDG_CONFIG_HOME/shell42` (falls back to `~/.config/shell42`).
pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("shell42")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

impl Config {
    /// Every setting with its default value, as TOML (`shell42 default-config`).
    pub fn default_toml() -> String {
        let body = toml::to_string_pretty(&Self::default()).expect("defaults serialize");
        format!(
            "# shell42 defaults (`shell42 default-config`). Copy what you want to change into\n\
             # ~/.config/shell42/config.toml; missing keys keep these values.\n\n{body}"
        )
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, Error> {
        toml::from_str(text).map_err(|e| Error::Parse { path: path.into(), source: Box::new(e) })
    }

    /// Loads `path`; a missing file yields the defaults.
    pub fn load(path: &Path) -> Result<Self, Error> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text, path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(Error::Io { path: path.into(), source }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_matches_defaults() {
        let ex = include_str!("../../../dist/config.example.toml");
        assert_eq!(Config::parse(ex, Path::new("example")).unwrap(), Config::default());
        assert_eq!(ex, Config::default_toml(), "regenerate: shell42 default-config > dist/config.example.toml");
    }

    #[test]
    fn empty_is_default() {
        assert_eq!(Config::parse("", Path::new("x")).unwrap(), Config::default());
    }

    #[test]
    fn partial_and_unknown_keys() {
        let c = Config::parse(
            "[bar]\nheight = 40\nitems = [\"clock\"]\n[theme]\nbg = \"#000000\"\n[future]\nx = 1\n",
            Path::new("x"),
        )
        .unwrap();
        assert_eq!(c.bar.height, 40);
        assert_eq!(c.bar.item_height, 36);
        assert_eq!(c.bar.items, vec!["clock"]);
        assert_eq!(c.theme.bg, Color::parse("#000").unwrap());
        assert_eq!(c.theme.fg, Theme::default().fg);
    }

    #[test]
    fn bad_value_is_error() {
        assert!(Config::parse("[bar]\nheight = \"tall\"", Path::new("x")).is_err());
        assert!(Config::parse("[theme]\nbg = \"#zzz\"", Path::new("x")).is_err());
    }

    #[test]
    fn outputs_filter() {
        let mut b = Bar::default();
        assert!(b.on_output("DP-1"));
        b.outputs = vec!["eDP-1".into()];
        assert!(b.on_output("eDP-1"));
        assert!(!b.on_output("DP-1"));
    }
}
