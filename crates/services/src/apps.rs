//! Desktop entries from the XDG data dirs. Only the `[Desktop Entry]` group is read
//! (action groups are parsed separately), so keys of different groups never mix.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub name: String,
    pub exec: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct App {
    /// Desktop file id, e.g. `org.gnome.Nautilus.desktop`.
    pub id: String,
    pub name: String,
    pub generic_name: Option<String>,
    pub comment: Option<String>,
    pub icon: Option<String>,
    /// Command line with field codes removed (shell syntax, as the spec defines).
    pub exec: String,
    pub terminal: bool,
    pub categories: Vec<String>,
    pub keywords: Vec<String>,
    pub actions: Vec<Action>,
}

/// `$XDG_DATA_HOME`, then `$XDG_DATA_DIRS`, plus Flatpak exports; earlier wins.
pub fn data_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut v = vec![std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"))];
    let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    v.extend(sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
    v.push(home.join(".local/share/flatpak/exports/share"));
    v.push("/var/lib/flatpak/exports/share".into());
    let mut seen = HashSet::new();
    v.retain(|p| seen.insert(p.clone()));
    v
}

/// Removes `%f %u …` field codes; `%%` becomes `%`.
pub fn strip_field_codes(exec: &str) -> String {
    let mut out = String::with_capacity(exec.len());
    let mut it = exec.chars().peekable();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        if it.next() == Some('%') {
            out.push('%');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn list(v: &str) -> Vec<String> {
    v.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

fn unescape(v: &str) -> String {
    v.replace("\\s", " ").replace("\\n", "\n").replace("\\t", "\t").replace("\\\\", "\\")
}

fn on_path(cmd: &str) -> bool {
    let p = Path::new(cmd);
    if p.is_absolute() {
        return p.exists();
    }
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(cmd).is_file()))
}

/// Parses one desktop file; `None` if it should not be shown.
pub fn parse(id: &str, text: &str, desktop: &str) -> Option<App> {
    let mut group = "";
    let mut main = std::collections::HashMap::new();
    let mut actions: Vec<(String, std::collections::HashMap<String, String>)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(g) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            group = g;
            if let Some(a) = g.strip_prefix("Desktop Action ") {
                actions.push((a.to_owned(), Default::default()));
            }
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), unescape(v.trim()));
        // Localised keys (Name[de]) are skipped: the C locale is used throughout.
        if k.contains('[') {
            continue;
        }
        if group == "Desktop Entry" {
            main.entry(k.to_owned()).or_insert(v);
        } else if group.starts_with("Desktop Action ")
            && let Some((_, m)) = actions.last_mut()
        {
            m.entry(k.to_owned()).or_insert(v);
        }
    }
    let get = |k: &str| main.get(k).map(String::as_str);
    let yes = |k: &str| get(k) == Some("true");
    if get("Type") != Some("Application") || yes("NoDisplay") || yes("Hidden") {
        return None;
    }
    let shows = |k: &str| get(k).map(list).is_some_and(|l| l.iter().any(|d| d.eq_ignore_ascii_case(desktop)));
    if get("OnlyShowIn").is_some() && !shows("OnlyShowIn") || shows("NotShowIn") {
        return None;
    }
    if let Some(t) = get("TryExec")
        && !on_path(t)
    {
        return None;
    }
    let name = get("Name")?.to_owned();
    let exec = strip_field_codes(get("Exec")?);
    if exec.is_empty() {
        return None;
    }
    let wanted: Vec<String> = get("Actions").map(list).unwrap_or_default();
    let actions = wanted
        .iter()
        .filter_map(|w| actions.iter().find(|(a, _)| a == w))
        .filter_map(|(_, m)| Some(Action { name: m.get("Name")?.clone(), exec: strip_field_codes(m.get("Exec")?) }))
        .collect();
    Some(App {
        id: id.to_owned(),
        name,
        generic_name: get("GenericName").map(str::to_owned),
        comment: get("Comment").map(str::to_owned),
        icon: get("Icon").filter(|s| !s.is_empty()).map(str::to_owned),
        exec,
        terminal: yes("Terminal"),
        categories: get("Categories").map(list).unwrap_or_default(),
        keywords: get("Keywords").map(list).unwrap_or_default(),
        actions,
    })
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            walk(&p, &format!("{prefix}{name}-"), out);
        } else if name.ends_with(".desktop") {
            out.push((format!("{prefix}{name}"), p));
        }
    }
}

/// All visible applications, sorted by name (case-insensitive). First id wins.
pub fn scan() -> Vec<App> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "Hyprland".into());
    let desktop = desktop.split(':').next().unwrap_or("Hyprland").to_owned();
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for d in data_dirs() {
        let mut files = Vec::new();
        walk(&d.join("applications"), "", &mut files);
        for (id, path) in files {
            // A hidden entry in a higher-priority dir still masks lower ones.
            if !seen.insert(id.clone()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            if let Some(a) = parse(&id, &text, &desktop) {
                apps.push(a);
            }
        }
    }
    apps.sort_by_cached_key(|a| a.name.to_lowercase());
    apps
}

/// App-menu categories in display order with their freedesktop keywords.
pub const CATEGORIES: &[(&str, &str, &[&str])] = &[
    ("Development", "\u{f0168}", &["Development", "IDE"]),
    ("Education", "\u{f0474}", &["Education"]),
    ("Game", "\u{f0297}", &["Game"]),
    ("Graphics", "\u{f03d8}", &["Graphics", "Photography", "2DGraphics", "3DGraphics", "RasterGraphics", "VectorGraphics"]),
    ("Internet", "\u{f059f}", &["Network", "WebBrowser", "Email", "InstantMessaging", "Chat", "IRCClient", "FileTransfer", "P2P"]),
    ("Multimedia", "\u{f075a}", &["AudioVideo", "Audio", "Video", "Midi", "Mixer", "Sequencer", "Tuner", "Player", "Recorder"]),
    ("Office", "\u{f0219}", &["Office", "Calendar", "ContactManagement", "Dictionary", "Finance", "Spreadsheet", "WordProcessor", "Presentation"]),
    ("Science", "\u{f0093}", &["Science", "Math", "Physics", "Chemistry", "Biology", "Astronomy", "Geography"]),
    ("Settings", "\u{f0493}", &["Settings", "DesktopSettings", "HardwareSettings"]),
    ("System", "\u{f048b}", &["System", "Monitor", "Security", "PackageManager", "TerminalEmulator", "Emulator"]),
    ("Utilities", "\u{f09ad}", &["Utility", "Accessibility", "Archiving", "Compression", "Calculator", "Clock", "FileManager", "FileTools", "TextEditor"]),
    ("Other", "\u{f062c}", &[]),
];

/// Menu category of an app: first matching category in `CATEGORIES` order.
pub fn category(app: &App) -> &'static str {
    CATEGORIES
        .iter()
        .find(|(_, _, keys)| keys.iter().any(|k| app.categories.iter().any(|c| c == k)))
        .map_or("Other", |(n, _, _)| n)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "[Desktop Entry]\nType=Application\nName=Files\nName[de]=Dateien\nExec=nautilus --new-window %U\nIcon=org.gnome.Nautilus\nCategories=GNOME;Utility;FileManager;\nActions=new;\n\n[Desktop Action new]\nName=New Window\nExec=nautilus --new-window\nIcon=wrong\n";

    #[test]
    fn parses_main_group_only() {
        let a = parse("n.desktop", FILE, "Hyprland").unwrap();
        assert_eq!(a.name, "Files");
        assert_eq!(a.exec, "nautilus --new-window");
        assert_eq!(a.icon.as_deref(), Some("org.gnome.Nautilus"));
        assert_eq!(a.actions, [Action { name: "New Window".into(), exec: "nautilus --new-window".into() }]);
        assert_eq!(category(&a), "Utilities");
    }

    #[test]
    fn hides_and_filters() {
        assert!(parse("x", &FILE.replace("Type=Application", "Type=Application\nNoDisplay=true"), "Hyprland").is_none());
        assert!(parse("x", &FILE.replace("Type=Application", "Type=Application\nOnlyShowIn=KDE;"), "Hyprland").is_none());
        assert!(parse("x", &FILE.replace("Type=Application", "Type=Application\nOnlyShowIn=Hyprland;"), "Hyprland").is_some());
        assert_eq!(strip_field_codes("foo %F --x=100%% %c"), "foo --x=100%");
    }
}
