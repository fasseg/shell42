//! Write-back that keeps the user's comments, ordering and unknown keys (`toml_edit`).

use std::path::Path;
use toml_edit::{DocumentMut, Item, Table, Value};

/// Sets `keys` (e.g. `["bar", "items"]`) to `value` in the file at `path`, creating
/// tables as needed. The write is atomic (temp file + rename).
pub fn set(path: &Path, keys: &[&str], value: impl Into<Value>) -> std::io::Result<()> {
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
    t[last] = Item::Value(value.into());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("toml.tmp.{}", std::process::id()));
    std::fs::write(&tmp, doc.to_string())?;
    std::fs::rename(&tmp, path)
}

pub fn set_list(path: &Path, keys: &[&str], items: &[String]) -> std::io::Result<()> {
    set(path, keys, Value::Array(items.iter().map(String::as_str).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
