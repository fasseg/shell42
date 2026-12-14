//! Colour themes: built-in presets plus installed theme files, picked by `theme.name`.
//!
//! The keys set under `[theme]` override the chosen theme. A theme file is
//! `<dir>/<name>.toml` and holds the same keys as `[theme]`, all optional. It can say
//! `inherits = "<built-in>"` to start from a preset. A theme file shadows a built-in of the same
//! name. Directories, first match wins: `$XDG_CONFIG_HOME/shell42/themes`,
//! `$XDG_DATA_HOME/shell42/themes`, `$XDG_DATA_DIRS/shell42/themes`.

use crate::Color;
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Theme {
    /// Built-in preset or installed theme file the colours start from.
    pub name: String,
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

pub const DEFAULT: &str = "default";

/// The colour keys. Picking a theme in the settings dialog removes these overrides.
pub const COLOR_KEYS: &[&str] =
    &["bg", "bg_dark", "bg_highlight", "fg", "fg_muted", "muted", "cyan", "blue", "yellow", "red", "green", "accent"];

/// Built-in presets in display order. Columns: bg, bg_dark, bg_highlight, fg, fg_muted, muted,
/// cyan, blue, yellow, red, green, accent.
const PRESETS: &[(&str, [&str; 12])] = &[
    (DEFAULT, ["#2c3947", "#13141e", "#24283b", "#c8cee0", "#808080", "#444b6a", "#0db9d7", "#7aa2f7", "#e0af68", "#f7768e", "#9ece6a", "#547a95"]),
    ("tokyo-night", ["#1a1b26", "#16161e", "#292e42", "#c0caf5", "#737aa2", "#414868", "#7dcfff", "#7aa2f7", "#e0af68", "#f7768e", "#9ece6a", "#3d59a1"]),
    ("catppuccin-mocha", ["#1e1e2e", "#11111b", "#313244", "#cdd6f4", "#7f849c", "#45475a", "#89dceb", "#89b4fa", "#f9e2af", "#f38ba8", "#a6e3a1", "#6e5a9e"]),
    ("gruvbox-dark", ["#282828", "#1d2021", "#3c3836", "#ebdbb2", "#a89984", "#504945", "#8ec07c", "#83a598", "#fabd2f", "#fb4934", "#b8bb26", "#458588"]),
    ("nord", ["#3b4252", "#2e3440", "#434c5e", "#eceff4", "#8c95a8", "#4c566a", "#88c0d0", "#81a1c1", "#ebcb8b", "#bf616a", "#a3be8c", "#5e81ac"]),
    ("dracula", ["#282a36", "#1e1f29", "#44475a", "#f8f8f2", "#8f96b8", "#6272a4", "#8be9fd", "#bd93f9", "#f1fa8c", "#ff5555", "#50fa7b", "#6d5bb0"]),
    ("rose-pine", ["#1f1d2e", "#191724", "#26233a", "#e0def4", "#908caa", "#403d52", "#ebbcba", "#c4a7e7", "#f6c177", "#eb6f92", "#9ccfd8", "#31748f"]),
    ("everforest", ["#2d353b", "#232a2e", "#3d484d", "#d3c6aa", "#9da9a0", "#475258", "#83c092", "#7fbbb3", "#dbbc7f", "#e67e80", "#a7c080", "#56755e"]),
    ("solarized-dark", ["#073642", "#002b36", "#0a4555", "#93a1a1", "#657b83", "#586e75", "#2aa198", "#268bd2", "#b58900", "#dc322f", "#859900", "#268bd2"]),
];

impl Default for Theme {
    fn default() -> Self {
        builtin(DEFAULT).expect("default preset exists")
    }
}

/// A built-in preset by name.
pub fn builtin(name: &str) -> Option<Theme> {
    let (name, c) = PRESETS.iter().find(|(n, _)| *n == name)?;
    let c = |i: usize| Color::parse(c[i]).expect("valid preset colour");
    Some(Theme {
        name: (*name).into(),
        bg: c(0),
        bg_dark: c(1),
        bg_highlight: c(2),
        fg: c(3),
        fg_muted: c(4),
        muted: c(5),
        cyan: c(6),
        blue: c(7),
        yellow: c(8),
        red: c(9),
        green: c(10),
        accent: c(11),
        radius: 10.0,
        anim_ms: 250,
        popup_alpha: 0.95,
    })
}

/// The keys of `[theme]` or a theme file, all optional.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Raw {
    name: Option<String>,
    /// Theme files only: the built-in to start from.
    inherits: Option<String>,
    bg: Option<Color>,
    bg_dark: Option<Color>,
    bg_highlight: Option<Color>,
    fg: Option<Color>,
    fg_muted: Option<Color>,
    muted: Option<Color>,
    cyan: Option<Color>,
    blue: Option<Color>,
    yellow: Option<Color>,
    red: Option<Color>,
    green: Option<Color>,
    accent: Option<Color>,
    radius: Option<f32>,
    anim_ms: Option<u32>,
    popup_alpha: Option<f32>,
}

impl Raw {
    fn apply(self, t: &mut Theme) {
        macro_rules! set {
            ($($f:ident),*) => { $(if let Some(v) = self.$f { t.$f = v; })* };
        }
        set!(bg, bg_dark, bg_highlight, fg, fg_muted, muted, cyan, blue, yellow, red, green, accent, radius, anim_ms, popup_alpha);
    }
}

impl<'de> Deserialize<'de> for Theme {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut raw = Raw::deserialize(d)?;
        let name = raw.name.take().unwrap_or_else(|| DEFAULT.into());
        let mut t = resolve(&name).map_err(serde::de::Error::custom)?;
        raw.apply(&mut t);
        Ok(t)
    }
}

/// Theme names double as file names, so keep them to a safe charset.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Directories searched for `<name>.toml`, highest priority first.
pub fn dirs() -> Vec<PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut out = vec![crate::config_dir().join("themes")];
    if let Some(d) = env("XDG_DATA_HOME").or_else(|| home.map(|h| h.join(".local/share"))) {
        out.push(d.join("shell42/themes"));
    }
    let sys = std::env::var("XDG_DATA_DIRS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    out.extend(sys.split(':').map(PathBuf::from).filter(|p| p.is_absolute()).map(|p| p.join("shell42/themes")));
    out
}

fn find_file(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter().map(|d| d.join(format!("{name}.toml"))).find(|p| p.is_file())
}

fn load_file(name: &str, path: &Path) -> Result<Theme, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_file(name, &text).map_err(|e| format!("{}: {e}", path.display()))
}

fn parse_file(name: &str, text: &str) -> Result<Theme, String> {
    let mut raw: Raw = toml::from_str(text).map_err(|e| e.to_string())?;
    let base = raw.inherits.take().unwrap_or_else(|| DEFAULT.into());
    let mut t = builtin(&base).ok_or_else(|| format!("inherits unknown built-in theme {base:?}"))?;
    raw.apply(&mut t);
    t.name = name.into();
    Ok(t)
}

fn resolve_in(name: &str, dirs: &[PathBuf]) -> Result<Theme, String> {
    if !valid_name(name) {
        return Err(format!("invalid theme name {name:?} (letters, digits, - and _ only)"));
    }
    if let Some(p) = find_file(name, dirs) {
        return load_file(name, &p);
    }
    builtin(name).ok_or_else(|| {
        let names: Vec<String> = list_in(dirs).into_iter().map(|t| t.name).collect();
        format!("unknown theme {name:?}; available: {}", names.join(", "))
    })
}

/// The theme called `name`: an installed file, else a built-in.
pub fn resolve(name: &str) -> Result<Theme, String> {
    resolve_in(name, &dirs())
}

fn list_in(dirs: &[PathBuf]) -> Vec<Theme> {
    let mut installed: Vec<String> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension()? == "toml").then(|| p.file_stem()?.to_str().map(str::to_owned))?
        })
        .filter(|n| valid_name(n))
        .collect();
    installed.sort();
    installed.dedup();
    let builtins = PRESETS.iter().map(|(n, _)| (*n).to_owned());
    let extra = installed.iter().filter(|n| builtin(n).is_none()).cloned().collect::<Vec<_>>();
    builtins.chain(extra).filter_map(|n| resolve_in(&n, dirs).ok()).collect()
}

/// Every usable theme: built-ins in preset order, then installed ones by name. Broken files are skipped.
pub fn list() -> Vec<Theme> {
    list_in(&dirs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_valid_and_unique() {
        for (i, (n, _)) in PRESETS.iter().enumerate() {
            assert!(valid_name(n));
            assert!(builtin(n).is_some());
            assert!(!PRESETS[..i].iter().any(|(m, _)| m == n), "duplicate {n}");
        }
    }

    #[test]
    fn names_are_sanitised() {
        assert!(resolve_in("../etc/passwd", &[]).is_err());
        assert!(resolve_in("", &[]).is_err());
        assert!(resolve_in("nope", &[]).unwrap_err().contains("nord"));
    }

    #[test]
    fn files_inherit_and_shadow() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = vec![dir.path().to_owned()];
        std::fs::write(dir.path().join("mine.toml"), "inherits = \"nord\"\naccent = \"#ff0000\"\nradius = 4.0\n").unwrap();
        std::fs::write(dir.path().join("dracula.toml"), "bg = \"#000000\"\n").unwrap();
        std::fs::write(dir.path().join("broken.toml"), "bg = 3\n").unwrap();
        let mine = resolve_in("mine", &dirs).unwrap();
        assert_eq!(mine.name, "mine");
        assert_eq!(mine.accent, Color::parse("#f00").unwrap());
        assert_eq!(mine.bg, builtin("nord").unwrap().bg);
        assert_eq!(mine.radius, 4.0);
        assert_eq!(resolve_in("dracula", &dirs).unwrap().bg, Color::parse("#000").unwrap());
        assert!(resolve_in("broken", &dirs).is_err());
        let names: Vec<String> = list_in(&dirs).into_iter().map(|t| t.name).collect();
        assert_eq!(names.len(), PRESETS.len() + 1);
        assert_eq!(names.last().map(String::as_str), Some("mine"));
    }

    #[test]
    fn config_overrides_preset() {
        let c = crate::Config::parse("[theme]\nname = \"gruvbox-dark\"\nred = \"#123456\"\n", Path::new("x")).unwrap();
        let g = builtin("gruvbox-dark").unwrap();
        assert_eq!(c.theme.name, "gruvbox-dark");
        assert_eq!(c.theme.bg, g.bg);
        assert_eq!(c.theme.red, Color::parse("#123456").unwrap());
        assert!(crate::Config::parse("[theme]\nname = \"no-such-theme\"\n", Path::new("x")).is_err());
    }
}
