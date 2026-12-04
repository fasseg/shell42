//! Minimal software-rendered UI host for wlr-layer-shell surfaces.
//!
//! `Shell<A>` owns the Wayland connection and every surface; the application (`A: App`) owns the
//! state and paints surfaces on request. Rendering is on-demand: a surface is repainted only after
//! `Ctx::redraw`, throttled by frame callbacks.

mod canvas;
mod geom;
mod hyprland;
pub mod icon;
pub mod image;
mod shell;
mod text;

pub use canvas::{Canvas, Corners};
pub use config::Color;
pub use geom::{Point, Rect};
pub use shell::{
    App, Ctx, KeyboardMode, LayerSpec, OutputRef, KeyEvent, PointerEvent, PointerKind, Shell, SurfaceId, run,
};
pub use smithay_client_toolkit::reexports::calloop;
pub use smithay_client_toolkit::seat::keyboard::{Keysym, Modifiers};
pub use smithay_client_toolkit::shell::wlr_layer::{Anchor, Layer};
pub use text::{Font, TextEngine, TextLayout};
pub use tiny_skia::{Pixmap, Transform};

/// Linux input button codes.
pub mod button {
    pub const LEFT: u32 = 0x110;
    pub const RIGHT: u32 = 0x111;
    pub const MIDDLE: u32 = 0x112;
}
