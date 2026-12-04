//! StatusNotifierItem host (system tray) via the `system-tray` crate.

use crate::runtime::{Sink, Update};
use system_tray::client::{ActivateRequest, Client, Event, UpdateEvent};
use system_tray::item::{IconPixmap, Status, StatusNotifierItem};
pub use system_tray::menu;
use system_tray::menu::TrayMenu;
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub struct Item {
    /// D-Bus address; the key for commands.
    pub address: String,
    pub id: String,
    pub title: Option<String>,
    pub icon_name: Option<String>,
    pub icon_theme_path: Option<String>,
    /// Largest pixmap offered (ARGB32, network byte order).
    pub icon_pixmap: Option<Pixmap>,
    pub needs_attention: bool,
    pub passive: bool,
    pub item_is_menu: bool,
    pub menu: Option<TrayMenu>,
    /// DBusMenu object path.
    pub menu_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pixmap {
    pub width: u32,
    pub height: u32,
    pub argb: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum TrayCmd {
    Activate { address: String, x: i32, y: i32 },
    Secondary { address: String, x: i32, y: i32 },
    MenuItem { address: String, menu_path: String, id: i32 },
}

fn best(p: &Option<Vec<IconPixmap>>) -> Option<Pixmap> {
    p.as_ref()?
        .iter()
        .filter(|i| i.width > 0 && i.height > 0 && i.pixels.len() == (i.width * i.height * 4) as usize)
        .max_by_key(|i| i.width * i.height)
        .map(|i| Pixmap { width: i.width as u32, height: i.height as u32, argb: i.pixels.clone() })
}

fn from_sni(address: &str, s: &StatusNotifierItem) -> Item {
    Item {
        address: address.into(),
        id: s.id.clone(),
        title: s.title.clone(),
        icon_name: s.icon_name.clone().filter(|n| !n.is_empty()),
        icon_theme_path: s.icon_theme_path.clone().filter(|p| !p.is_empty()),
        icon_pixmap: best(&s.icon_pixmap),
        needs_attention: s.status == Status::NeedsAttention,
        passive: s.status == Status::Passive,
        item_is_menu: s.item_is_menu,
        menu: None,
        menu_path: s.menu.clone(),
    }
}

pub(crate) async fn run(sink: Sink, mut cmds: mpsc::UnboundedReceiver<TrayCmd>) {
    let client = match Client::new().await {
        Ok(c) => c,
        Err(e) => return log::warn!("tray: {e}"),
    };
    let mut events = client.subscribe();
    let mut items: Vec<Item> = Vec::new();
    // Items registered before we subscribed.
    if let Ok(map) = client.items().lock() {
        for (addr, (sni, menu)) in map.iter() {
            let mut it = from_sni(addr, sni);
            it.menu = menu.clone();
            items.push(it);
        }
    }
    sink(Update::Tray(items.clone()));
    loop {
        tokio::select! {
            ev = events.recv() => {
                let ev = match ev {
                    Ok(ev) => ev,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return,
                };
                let changed = apply(&mut items, ev);
                if changed {
                    sink(Update::Tray(items.clone()));
                }
            }
            Some(cmd) = cmds.recv() => {
                let req = match cmd {
                    TrayCmd::Activate { address, x, y } => ActivateRequest::Default { address, x, y },
                    TrayCmd::Secondary { address, x, y } => ActivateRequest::Secondary { address, x, y },
                    TrayCmd::MenuItem { address, menu_path, id } => ActivateRequest::MenuItem { address, menu_path, submenu_id: id },
                };
                if let Err(e) = client.activate(req).await {
                    log::warn!("tray activate: {e}");
                }
            }
        }
    }
}

fn apply(items: &mut Vec<Item>, ev: Event) -> bool {
    match ev {
        Event::Add(addr, sni) => {
            let it = from_sni(&addr, &sni);
            match items.iter_mut().find(|i| i.address == addr) {
                Some(old) => *old = Item { menu: old.menu.take(), ..it },
                None => items.push(it),
            }
            true
        }
        Event::Remove(addr) => {
            let n = items.len();
            items.retain(|i| i.address != addr);
            n != items.len()
        }
        Event::Update(addr, up) => {
            let Some(it) = items.iter_mut().find(|i| i.address == addr) else { return false };
            match up {
                UpdateEvent::Icon { icon_name, icon_pixmap } => {
                    it.icon_name = icon_name.filter(|n| !n.is_empty());
                    it.icon_pixmap = best(&icon_pixmap);
                }
                UpdateEvent::Status(s) => {
                    it.needs_attention = s == Status::NeedsAttention;
                    it.passive = s == Status::Passive;
                }
                UpdateEvent::Title(t) => it.title = t,
                UpdateEvent::Menu(m) => it.menu = Some(m),
                // Menu diffs/attention/overlay/tooltip: the popup re-reads on open (M2).
                _ => return false,
            }
            true
        }
    }
}
