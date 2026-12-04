use notify::{EventKind, RecursiveMode, Watcher as _};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

/// Watches the config file's directory (editors replace files atomically, so watching the file
/// itself loses the watch) and calls `on_change` once per burst of writes, debounced.
/// Watching stops when the returned `Watcher` is dropped.
pub fn watch(
    path: &Path,
    debounce: Duration,
    on_change: impl Fn() + Send + 'static,
) -> notify::Result<Watcher> {
    let dir = path.parent().unwrap_or(Path::new(".")).to_owned();
    std::fs::create_dir_all(&dir).ok();
    let name = path.file_name().map(ToOwned::to_owned);
    let (tx, rx) = mpsc::channel::<()>();

    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(ev) = res else { return };
        let relevant = matches!(ev.kind, EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_))
            && ev.paths.iter().any(|p| p.file_name() == name.as_deref());
        if relevant {
            tx.send(()).ok();
        }
    })?;
    watcher.watch(&dir, RecursiveMode::NonRecursive)?;

    std::thread::Builder::new()
        .name("config-watch".into())
        .spawn(move || {
            while rx.recv().is_ok() {
                while rx.recv_timeout(debounce).is_ok() {}
                on_change();
            }
        })
        .expect("spawn config watcher");
    Ok(Watcher(watcher))
}

/// Keeps a config watch alive.
pub struct Watcher(#[allow(dead_code)] notify::RecommendedWatcher);
