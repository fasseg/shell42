//! Hyprland-specific protocols: global shortcuts and toplevel export (window capture).

use crate::shell::{App, Shell};
use smithay_client_toolkit::{
    dispatch2::Dispatch2,
    reexports::client::{Connection, QueueHandle, WEnum, protocol::wl_shm},
    shm::slot::{Buffer, SlotPool},
};
use tiny_skia::Pixmap;
use wayland_protocols_hyprland::global_shortcuts::v1::client::{
    hyprland_global_shortcut_v1 as gs, hyprland_global_shortcuts_manager_v1 as gsm,
};
use wayland_protocols_hyprland::toplevel_export::v1::client::{
    hyprland_toplevel_export_frame_v1 as frame, hyprland_toplevel_export_manager_v1 as tem,
};

pub(crate) type ShortcutsManager = gsm::HyprlandGlobalShortcutsManagerV1;
pub(crate) type ExportManager = tem::HyprlandToplevelExportManagerV1;

/// User data of a registered shortcut: its id.
pub struct ShortcutData(pub(crate) String);

pub(crate) struct PendingCapture {
    pub token: u64,
    frame: frame::HyprlandToplevelExportFrameV1,
    /// (format, width, height, stride) of the first shm format we can read.
    info: Option<(wl_shm::Format, u32, u32, u32)>,
    y_invert: bool,
    buffer: Option<Buffer>,
}

impl<A: App> Dispatch2<gsm::HyprlandGlobalShortcutsManagerV1, Shell<A>> for crate::shell::NoEvents {
    fn event(&self, _: &mut Shell<A>, _: &gsm::HyprlandGlobalShortcutsManagerV1, _: gsm::Event, _: &Connection, _: &QueueHandle<Shell<A>>) {}
}

impl<A: App> Dispatch2<tem::HyprlandToplevelExportManagerV1, Shell<A>> for crate::shell::NoEvents {
    fn event(&self, _: &mut Shell<A>, _: &tem::HyprlandToplevelExportManagerV1, _: tem::Event, _: &Connection, _: &QueueHandle<Shell<A>>) {}
}

impl<A: App> Dispatch2<gs::HyprlandGlobalShortcutV1, Shell<A>> for ShortcutData {
    fn event(&self, shell: &mut Shell<A>, _: &gs::HyprlandGlobalShortcutV1, event: gs::Event, _: &Connection, _: &QueueHandle<Shell<A>>) {
        let pressed = match event {
            gs::Event::Pressed { .. } => true,
            gs::Event::Released { .. } => false,
            _ => return,
        };
        shell.app.shortcut(&mut shell.ctx, &self.0, pressed);
    }
}

/// User data of a capture frame: the app's token.
pub struct CaptureData(pub(crate) u64);

fn readable(f: wl_shm::Format) -> bool {
    matches!(f, wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888 | wl_shm::Format::Abgr8888 | wl_shm::Format::Xbgr8888)
}

impl<A: App> Dispatch2<frame::HyprlandToplevelExportFrameV1, Shell<A>> for CaptureData {
    fn event(
        &self,
        shell: &mut Shell<A>,
        _: &frame::HyprlandToplevelExportFrameV1,
        event: frame::Event,
        _: &Connection,
        _: &QueueHandle<Shell<A>>,
    ) {
        let ctx = &mut shell.ctx;
        let Some(i) = ctx.captures.iter().position(|c| c.token == self.0) else { return };
        match event {
            frame::Event::Buffer { format: WEnum::Value(f), width, height, stride } => {
                if ctx.captures[i].info.is_none() && readable(f) {
                    ctx.captures[i].info = Some((f, width, height, stride));
                }
            }
            frame::Event::Flags { flags: WEnum::Value(fl) } => {
                ctx.captures[i].y_invert = fl.contains(frame::Flags::YInvert);
            }
            frame::Event::BufferDone => {
                let Some((f, w, h, stride)) = ctx.captures[i].info else {
                    finish(shell, i, None);
                    return;
                };
                let pool = match &mut ctx.capture_pool {
                    Some(p) => p,
                    None => match SlotPool::new((stride * h) as usize, &ctx.shm) {
                        Ok(p) => ctx.capture_pool.insert(p),
                        Err(e) => {
                            log::warn!("capture pool: {e}");
                            finish(shell, i, None);
                            return;
                        }
                    },
                };
                match pool.create_buffer(w as i32, h as i32, stride as i32, f) {
                    Ok((buf, _)) => {
                        ctx.captures[i].frame.copy(buf.wl_buffer(), 1);
                        ctx.captures[i].buffer = Some(buf);
                    }
                    Err(e) => {
                        log::warn!("capture buffer: {e}");
                        finish(shell, i, None);
                    }
                }
            }
            frame::Event::Ready { .. } => {
                let pix = read_pixels(shell, i);
                finish(shell, i, pix);
            }
            frame::Event::Failed => finish(shell, i, None),
            _ => {}
        }
    }
}

fn read_pixels<A: App>(shell: &mut Shell<A>, i: usize) -> Option<Pixmap> {
    let ctx = &mut shell.ctx;
    let c = &mut ctx.captures[i];
    let (f, w, h, stride) = c.info?;
    let pool = ctx.capture_pool.as_mut()?;
    let data = c.buffer.as_mut()?.canvas(pool)?;
    let mut pm = Pixmap::new(w, h)?;
    let out = pm.data_mut();
    let (bgr, opaque) = match f {
        wl_shm::Format::Argb8888 => (true, false),
        wl_shm::Format::Xrgb8888 => (true, true),
        wl_shm::Format::Abgr8888 => (false, false),
        _ => (false, true),
    };
    for y in 0..h as usize {
        let sy = if c.y_invert { h as usize - 1 - y } else { y };
        let src = &data[sy * stride as usize..][..w as usize * 4];
        let dst = &mut out[y * w as usize * 4..][..w as usize * 4];
        for (s, d) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0.iter_mut()) {
            let (r, b) = if bgr { (s[2], s[0]) } else { (s[0], s[2]) };
            // Compositor buffers are premultiplied, like tiny-skia.
            d.copy_from_slice(&[r, s[1], b, if opaque { 255 } else { s[3] }]);
        }
    }
    Some(pm)
}

fn finish<A: App>(shell: &mut Shell<A>, i: usize, pix: Option<Pixmap>) {
    let c = shell.ctx.captures.remove(i);
    c.frame.destroy();
    let token = c.token;
    drop(c);
    // Full-size frames are large: release the pool once nothing is in flight.
    if shell.ctx.captures.is_empty() {
        shell.ctx.capture_pool = None;
    }
    shell.app.captured(&mut shell.ctx, token, pix);
}

impl PendingCapture {
    pub(crate) fn new(token: u64, frame: frame::HyprlandToplevelExportFrameV1) -> Self {
        Self { token, frame, info: None, y_invert: false, buffer: None }
    }
}
