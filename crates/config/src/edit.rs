//! Write-back that keeps the user's comments, ordering and unknown keys (`toml_edit`).

use std::path::Path;
use toml_edit::{DocumentMut, Item, Table, Value};

/// Sets `keys` (e.g. `["bar", "items"]`) to `value` in the file at `path`, creating
/// tables as needed. Refuses edits that would not load; the write is atomic (temp file + rename).
pub fn set(path: &Path, keys: &[&str], value: impl Into<Value>) -> std::io::Result<()> {
    set_and_clear(path, keys, value, &[])
}

/// Like [`set`], and also removes the sibling keys `clear` from the same table in one write.
pub fn set_and_clear(path: &Path, keys: &[&str], value: impl Into<Value>, clear: &[&str]) -> std::io::Result<()> {
    let (last, tables) = keys.split_last().ok_or_else(|| std::io::Error::other("empty key"))?;
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let mut doc: DocumentMut = text.parse().map_err(std::io::Error::other)?;
    let mut t: &mut Table = doc.as_table_mut();
    for k in tables {
        let item = t.entry(k).or_insert_with(|| Item::Table(Table::new()));
        t = item.as_table_mut().ok_or_else(|| std::io::Error::other(format!("{k} is not a table")))?;
    }
    for k in clear {
        t.remove(k);
    }
    t[last] = Item::Value(value.into());
    let out = doc.to_string();
    crate::Config::parse(&out, path).map_err(|e| std::io::Error::other(e.to_string()))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("toml.tmp.{}", std::process::id()));
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, path)
}

/// A settable scalar or string list (what the settings dialog writes).
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<String>),
}

impl From<Val> for Value {
    fn from(v: Val) -> Self {
        match v {
            Val::Bool(b) => b.into(),
            Val::Int(i) => i.into(),
            Val::Float(f) => f.into(),
            Val::Str(s) => s.into(),
            Val::List(l) => Value::Array(l.iter().map(String::as_str).collect()),
        }
    }
}

/// Current value at a dotted path (`"bar.stripe"`) of `cfg`.
pub fn get(cfg: &crate::Config, path: &str) -> Option<Val> {
    let mut v = toml::Value::try_from(cfg).ok()?;
    for k in path.split('.') {
        v = v.as_table_mut()?.remove(k)?;
    }
    Some(match v {
        toml::Value::Boolean(b) => Val::Bool(b),
        toml::Value::Integer(i) => Val::Int(i),
        toml::Value::Float(f) => Val::Float(f),
        toml::Value::String(s) => Val::Str(s),
        toml::Value::Array(a) => Val::List(a.into_iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()),
        _ => return None,
    })
}

pub fn set_list(path: &Path, keys: &[&str], items: &[String]) -> std::io::Result<()> {
    set(path, keys, Value::Array(items.iter().map(String::as_str).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_paths() {
        let c = crate::Config::default();
        assert_eq!(get(&c, "bar.stripe"), Some(Val::Int(8)));
        assert_eq!(get(&c, "notifications.position"), Some(Val::Str("top-right".into())));
        assert_eq!(get(&c, "theme.bg"), Some(Val::Str("#2c3947".into())));
        assert!(matches!(get(&c, "osd.kinds"), Some(Val::List(l)) if l.len() == 4));
        assert_eq!(get(&c, "nope.x"), None);
    }

    #[test]
    fn refuses_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        std::fs::write(&p, "[bar]\nitem_height = 40\n").unwrap();
        assert!(set(&p, &["theme", "bg"], "nope").is_err());
        assert!(set(&p, &["bar", "item_height"], "tall").is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "[bar]\nitem_height = 40\n");
    }

    #[test]
    fn keeps_comments_and_creates_tables() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        std::fs::write(&p, "# mine\n[bar]\nheight = 40 # tall\n").unwrap();
        set_list(&p, &["bar", "items"], &["clock".into(), "power".into()]).unwrap();
        set(&p, &["temperature", "sensor"], "k10temp").unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.contains("# mine") && t.contains("height = 40 # tall"));
        let c = crate::Config::parse(&t, &p).unwrap();
        assert_eq!(c.bar.items, ["clock", "power"]);
        assert_eq!(c.temperature.sensor, "k10temp");
    }

    #[test]
    fn set_clears_siblings() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        std::fs::write(&p, "[theme]\nbg = \"#000000\"\nradius = 4.0\n").unwrap();
        set_and_clear(&p, &["theme", "name"], "nord", crate::theme::COLOR_KEYS).unwrap();
        let c = crate::Config::load(&p).unwrap();
        assert_eq!(c.theme.name, "nord");
        assert_eq!(c.theme.bg, crate::theme::builtin("nord").unwrap().bg);
        assert_eq!(c.theme.radius, 4.0);
    }
}
