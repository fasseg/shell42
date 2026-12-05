use crate::canvas::Canvas;
use crate::geom::Point;
use crate::hyprland::{CaptureData, ExportManager, PendingCapture, ShortcutData, ShortcutsManager};
use crate::text::TextEngine;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_dispatch2, delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{EventLoop, LoopHandle, LoopSignal},
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, Proxy, QueueHandle,
            globals::{GlobalList, registry_queue_init},
            protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
        },
        protocols::wp::{
            fractional_scale::v1::client::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1},
            idle_inhibit::zv1::client::{zwp_idle_inhibit_manager_v1, zwp_idle_inhibitor_v1},
            viewporter::client::{wp_viewport, wp_viewporter},
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent as SctkKeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent as SctkPointerEvent, PointerEventKind, PointerHandler},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use std::time::{Duration, Instant};
use tiny_skia::PixmapMut;

/// Opaque handle to a surface owned by the shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SurfaceId(u64);

/// An output as seen by the app. `name` is the connector (e.g. `DP-8`).
#[derive(Debug, Clone)]
pub struct OutputRef {
    pub wl: wl_output::WlOutput,
    pub name: String,
    pub description: String,
    /// Logical size, if known.
    pub logical_size: Option<(i32, i32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardMode {
    None,
    OnDemand,
    Exclusive,
}

/// Parameters of a new layer surface.
#[derive(Debug, Clone)]
pub struct LayerSpec {
    pub namespace: String,
    pub layer: Layer,
    pub anchor: Anchor,
    /// Logical size; 0 on an axis anchored on both sides = stretch.
    pub size: (u32, u32),
    pub exclusive_zone: i32,
    /// top, right, bottom, left.
    pub margin: (i32, i32, i32, i32),
    pub keyboard: KeyboardMode,
    /// Uniform colour: painted into a 1×1 buffer stretched by the viewport (saves memory
    /// for full-output shields/backdrops).
    pub solid: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerKind {
    Enter,
    Leave,
    Motion,
    Press(u32),
    Release(u32),
    /// Vertical / horizontal scroll in steps (+ = down/right).
    Scroll { dx: f64, dy: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerEvent {
    pub surface: SurfaceId,
    pub pos: Point,
    pub kind: PointerKind,
}

#[derive(Debug, Clone)]
pub struct KeyEvent {
    /// Surface holding keyboard focus.
    pub surface: SurfaceId,
    pub keysym: Keysym,
    /// Text produced by the key, if any.
    pub utf8: Option<String>,
    pub mods: Modifiers,
    pub pressed: bool,
}

/// The application driven by the shell.
pub trait App: Sized + 'static {
    /// Called once the loop is up; register timers/channels on `ctx.loop_handle()`.
    fn init(&mut self, ctx: &mut Ctx<Self>);
    fn output_added(&mut self, ctx: &mut Ctx<Self>, output: &OutputRef);
    fn output_removed(&mut self, ctx: &mut Ctx<Self>, output: &OutputRef);
    /// Paint `id`. The canvas is cleared to transparent.
    fn draw(&mut self, text: &mut TextEngine, id: SurfaceId, canvas: &mut Canvas);
    fn pointer(&mut self, ctx: &mut Ctx<Self>, ev: PointerEvent);
    /// The compositor closed `id` (e.g. its output went away); the surface is already gone.
    fn surface_closed(&mut self, _ctx: &mut Ctx<Self>, _id: SurfaceId) {}
    /// A `shell42:<name>` global shortcut was pressed or released.
    fn shortcut(&mut self, _ctx: &mut Ctx<Self>, _name: &str, _pressed: bool) {}
    /// Key press/repeat (`pressed`) or release on the focused surface.
    fn key(&mut self, _ctx: &mut Ctx<Self>, _ev: KeyEvent) {}
    /// Keyboard focus moved to `Some(surface)` or away from all our surfaces.
    fn keyboard_focus(&mut self, _ctx: &mut Ctx<Self>, _surface: Option<SurfaceId>) {}
    /// Modifier state changed while `surface` has keyboard focus.
    fn modifiers(&mut self, _ctx: &mut Ctx<Self>, _surface: SurfaceId, _mods: Modifiers) {}
    /// Result of `Ctx::capture_window` (`None` = failed).
    fn captured(&mut self, _ctx: &mut Ctx<Self>, _token: u64, _frame: Option<tiny_skia::Pixmap>) {}
}

struct Surface {
    id: SurfaceId,
    layer: LayerSurface,
    output: wl_output::WlOutput,
    viewport: Option<wp_viewport::WpViewport>,
    fractional: Option<wp_fractional_scale_v1::WpFractionalScaleV1>,
    /// Scale in 1/120 units (fractional-scale-v1 convention).
    scale120: u32,
    size: (u32, u32),
    configured: bool,
    dirty: bool,
    frame_pending: bool,
    /// Repaint on every frame until then.
    animate_until: Option<Instant>,
    solid: bool,
    pool: Option<SlotPool>,
    inhibitor: Option<zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1>,
}

impl Drop for Surface {
    fn drop(&mut self) {
        if let Some(i) = self.inhibitor.take() {
            i.destroy();
        }
        if let Some(f) = self.fractional.take() {
            f.destroy();
        }
        if let Some(v) = self.viewport.take() {
            v.destroy();
        }
    }
}

/// Everything the app may touch besides its own state.
pub struct Ctx<A: App> {
    qh: QueueHandle<Shell<A>>,
    loop_handle: LoopHandle<'static, Shell<A>>,
    signal: LoopSignal,
    compositor: CompositorState,
    layer_shell: LayerShell,
    pub(crate) shm: Shm,
    fractional: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    idle_mgr: Option<zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1>,
    surfaces: Vec<Surface>,
    next_id: u64,
    pub text: TextEngine,
    shortcuts_mgr: Option<ShortcutsManager>,
    shortcuts: Vec<wayland_protocols_hyprland::global_shortcuts::v1::client::hyprland_global_shortcut_v1::HyprlandGlobalShortcutV1>,
    export_mgr: Option<ExportManager>,
    pub(crate) captures: Vec<PendingCapture>,
    pub(crate) capture_pool: Option<SlotPool>,
    next_token: u64,
    kbd_focus: Option<SurfaceId>,
    mods: Modifiers,
}

fn keyboard_mode(m: KeyboardMode) -> KeyboardInteractivity {
    match m {
        KeyboardMode::None => KeyboardInteractivity::None,
        KeyboardMode::OnDemand => KeyboardInteractivity::OnDemand,
        KeyboardMode::Exclusive => KeyboardInteractivity::Exclusive,
    }
}

impl<A: App> Ctx<A> {
    pub fn loop_handle(&self) -> LoopHandle<'static, Shell<A>> {
        self.loop_handle.clone()
    }

    pub fn exit(&self) {
        self.signal.stop();
    }

    pub fn create_layer(&mut self, output: &OutputRef, spec: &LayerSpec) -> SurfaceId {
        let id = SurfaceId(self.next_id);
        self.next_id += 1;
        let wl = self.compositor.create_surface(&self.qh);
        let fractional = self.fractional.as_ref().map(|m| m.get_fractional_scale(&wl, &self.qh, FracData(id)));
        let viewport = self.viewporter.as_ref().map(|v| v.get_viewport(&wl, &self.qh, NoEvents));
        let layer = self.layer_shell.create_layer_surface(
            &self.qh,
            wl,
            spec.layer,
            Some(spec.namespace.clone()),
            Some(&output.wl),
        );
        layer.set_anchor(spec.anchor);
        layer.set_size(spec.size.0, spec.size.1);
        layer.set_exclusive_zone(spec.exclusive_zone);
        let (t, r, b, l) = spec.margin;
        layer.set_margin(t, r, b, l);
        layer.set_keyboard_interactivity(keyboard_mode(spec.keyboard));
        layer.commit();
        self.surfaces.push(Surface {
            id,
            layer,
            output: output.wl.clone(),
            viewport,
            fractional,
            scale120: 120,
            size: spec.size,
            configured: false,
            dirty: true,
            frame_pending: false,
            animate_until: None,
            solid: spec.solid,
            pool: None,
            inhibitor: None,
        });
        id
    }

    pub fn destroy(&mut self, id: SurfaceId) {
        self.surfaces.retain(|s| s.id != id);
    }

    /// Marks a surface for repaint; painting happens after the current dispatch.
    pub fn redraw(&mut self, id: SurfaceId) {
        if let Some(s) = self.surfaces.iter_mut().find(|s| s.id == id) {
            s.dirty = true;
        }
    }

    /// Repaints `id` every frame for `dur` (plus once more at the end).
    pub fn animate(&mut self, id: SurfaceId, dur: Duration) {
        if let Some(s) = self.surfaces.iter_mut().find(|s| s.id == id) {
            let until = Instant::now() + dur;
            s.animate_until = Some(s.animate_until.map_or(until, |u| u.max(until)));
            s.dirty = true;
        }
    }

    /// Makes `id` ignore pointer input (clicks fall through).
    pub fn set_click_through(&mut self, id: SurfaceId) {
        let Some(s) = self.surfaces.iter().find(|s| s.id == id) else { return };
        match smithay_client_toolkit::compositor::Region::new(&self.compositor) {
            Ok(r) => {
                s.layer.wl_surface().set_input_region(Some(r.wl_region()));
                s.layer.commit();
            }
            Err(e) => log::warn!("input region: {e}"),
        }
    }

    /// Inhibits idling while `id` is mapped. False if the compositor lacks the protocol.
    pub fn set_idle_inhibit(&mut self, id: SurfaceId, on: bool) -> bool {
        let Some(mgr) = &self.idle_mgr else { return false };
        let Some(s) = self.surfaces.iter_mut().find(|s| s.id == id) else { return false };
        match (on, s.inhibitor.take()) {
            (true, Some(i)) => s.inhibitor = Some(i),
            (true, None) => s.inhibitor = Some(mgr.create_inhibitor(s.layer.wl_surface(), &self.qh, NoEvents)),
            (false, Some(i)) => i.destroy(),
            (false, None) => {}
        }
        true
    }

    pub fn set_keyboard(&mut self, id: SurfaceId, mode: KeyboardMode) {
        if let Some(s) = self.surfaces.iter().find(|s| s.id == id) {
            s.layer.set_keyboard_interactivity(keyboard_mode(mode));
            s.layer.commit();
        }
    }

    pub fn set_margin(&mut self, id: SurfaceId, margin: (i32, i32, i32, i32)) {
        if let Some(s) = self.surfaces.iter().find(|s| s.id == id) {
            let (t, r, b, l) = margin;
            s.layer.set_margin(t, r, b, l);
            s.layer.commit();
        }
    }

    pub fn keyboard_focus(&self) -> Option<SurfaceId> {
        self.kbd_focus
    }

    /// Current keyboard modifier state.
    pub fn modifiers(&self) -> Modifiers {
        self.mods
    }

    pub fn redraw_all(&mut self) {
        for s in &mut self.surfaces {
            s.dirty = true;
        }
    }

    pub fn set_size(&mut self, id: SurfaceId, w: u32, h: u32) {
        if let Some(s) = self.surfaces.iter_mut().find(|s| s.id == id) {
            s.layer.set_size(w, h);
            s.layer.commit();
        }
    }

    pub fn set_exclusive_zone(&mut self, id: SurfaceId, zone: i32) {
        if let Some(s) = self.surfaces.iter().find(|s| s.id == id) {
            s.layer.set_exclusive_zone(zone);
            s.layer.commit();
        }
    }

    /// Current logical size and scale of a surface.
    pub fn geometry(&self, id: SurfaceId) -> Option<((u32, u32), f32)> {
        self.surfaces.iter().find(|s| s.id == id).map(|s| (s.size, s.scale120 as f32 / 120.0))
    }

    /// Registers `shell42:<id>`; Hyprland binds it with `hl.dsp.global("shell42:<id>")`.
    /// Returns false when the compositor lacks the protocol.
    pub fn register_shortcut(&mut self, id: &str, description: &str) -> bool {
        let Some(m) = &self.shortcuts_mgr else { return false };
        let sc = m.register_shortcut(id.into(), "shell42".into(), description.into(), String::new(), &self.qh, ShortcutData(id.into()));
        self.shortcuts.push(sc);
        true
    }

    /// Captures a window by its Hyprland address (`0x…`). The result arrives via
    /// `App::captured` with the returned token. `None` if capture is unavailable.
    pub fn capture_window(&mut self, address: &str, overlay_cursor: bool) -> Option<u64> {
        let m = self.export_mgr.as_ref()?;
        let addr = u64::from_str_radix(address.trim_start_matches("0x"), 16).ok()?;
        let token = self.next_token;
        self.next_token += 1;
        // Hyprland identifies toplevels by the low 32 bits of the window address.
        let frame = m.capture_toplevel(overlay_cursor as i32, (addr & 0xffff_ffff) as u32, &self.qh, CaptureData(token));
        self.captures.push(PendingCapture::new(token, frame));
        Some(token)
    }

    fn index_of_wl(&self, wl: &wl_surface::WlSurface) -> Option<usize> {
        self.surfaces.iter().position(|s| s.layer.wl_surface() == wl)
    }
}

/// Wayland state + app. Public only because calloop callbacks receive it.
pub struct Shell<A: App> {
    pub app: A,
    pub ctx: Ctx<A>,
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    known_outputs: Vec<OutputRef>,
}

/// Runs the shell until `Ctx::exit`; hands the app back for shutdown work.
pub fn run<A: App>(app: A) -> Result<A, Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, queue) = registry_queue_init::<Shell<A>>(&conn)?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<'static, Shell<A>> = EventLoop::try_new()?;
    WaylandSource::new(conn, queue).insert(event_loop.handle()).map_err(|e| e.error)?;

    let ctx = Ctx {
        qh: qh.clone(),
        loop_handle: event_loop.handle(),
        signal: event_loop.get_signal(),
        compositor: CompositorState::bind(&globals, &qh)?,
        layer_shell: LayerShell::bind(&globals, &qh)?,
        shm: Shm::bind(&globals, &qh)?,
        fractional: bind_opt(&globals, &qh),
        viewporter: bind_opt(&globals, &qh),
        idle_mgr: bind_opt(&globals, &qh),
        surfaces: Vec::new(),
        next_id: 1,
        text: TextEngine::new(),
        shortcuts_mgr: bind_opt(&globals, &qh),
        shortcuts: Vec::new(),
        export_mgr: globals.bind::<ExportManager, _, _>(&qh, 1..=2, NoEvents).ok(),
        captures: Vec::new(),
        capture_pool: None,
        next_token: 1,
        kbd_focus: None,
        mods: Modifiers::default(),
    };
    if ctx.fractional.is_none() || ctx.viewporter.is_none() {
        log::warn!("no fractional-scale/viewporter; falling back to integer scaling");
    }
    let mut shell = Shell {
        app,
        ctx,
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        pointer: None,
        keyboard: None,
        known_outputs: Vec::new(),
    };
    shell.app.init(&mut shell.ctx);
    event_loop.run(None, &mut shell, |shell| shell.flush())?;
    Ok(shell.app)
}

fn bind_opt<I, A>(globals: &GlobalList, qh: &QueueHandle<Shell<A>>) -> Option<I>
where
    I: Proxy + 'static,
    A: App,
    Shell<A>: smithay_client_toolkit::reexports::client::Dispatch<I, NoEvents>,
{
    globals.bind::<I, _, _>(qh, 1..=1, NoEvents).ok()
}

impl<A: App> Shell<A> {
    /// Paints every dirty, configured surface that is not waiting for a frame callback.
    fn flush(&mut self) {
        for i in 0..self.ctx.surfaces.len() {
            let s = &self.ctx.surfaces[i];
            if s.dirty && s.configured && !s.frame_pending {
                self.paint(i);
            }
        }
    }

    fn paint(&mut self, i: usize) {
        let Ctx { surfaces, text, shm, qh, .. } = &mut self.ctx;
        let s = &mut surfaces[i];
        let scale = s.scale120 as f32 / 120.0;
        let int_scale = if s.viewport.is_some() { 1 } else { s.scale120.div_ceil(120).max(1) as i32 };
        let (bw, bh) = if s.solid && s.viewport.is_some() {
            (1, 1)
        } else if s.viewport.is_some() {
            ((s.size.0 as f32 * scale).round() as u32, (s.size.1 as f32 * scale).round() as u32)
        } else {
            (s.size.0 * int_scale as u32, s.size.1 * int_scale as u32)
        };
        if bw == 0 || bh == 0 {
            return;
        }
        let pool = match &mut s.pool {
            Some(p) => p,
            None => match SlotPool::new((bw * bh * 4) as usize, shm) {
                Ok(p) => s.pool.insert(p),
                Err(e) => {
                    log::error!("shm pool: {e}");
                    return;
                }
            },
        };
        // Abgr8888 is R,G,B,A in memory on little-endian, i.e. tiny-skia's layout.
        let (buffer, data) =
            match pool.create_buffer(bw as i32, bh as i32, bw as i32 * 4, wl_shm::Format::Abgr8888) {
                Ok(b) => b,
                Err(e) => {
                    log::error!("shm buffer: {e}");
                    return;
                }
            };
        data.fill(0);
        let Some(pm) = PixmapMut::from_bytes(data, bw, bh) else { return };
        let canvas_scale = if s.solid && s.viewport.is_some() {
            1.0 / s.size.0.max(1) as f32
        } else if s.viewport.is_some() {
            scale
        } else {
            int_scale as f32
        };
        let mut canvas = Canvas::new(pm, canvas_scale);
        self.app.draw(text, s.id, &mut canvas);

        let wl = s.layer.wl_surface();
        match &s.viewport {
            Some(v) => v.set_destination(s.size.0 as i32, s.size.1 as i32),
            None => wl.set_buffer_scale(int_scale),
        }
        wl.damage_buffer(0, 0, bw as i32, bh as i32);
        wl.frame(qh, FrameCallbackData(wl.clone()));
        if let Err(e) = buffer.attach_to(wl) {
            log::error!("attach: {e}");
            return;
        }
        s.layer.commit();
        s.dirty = false;
        s.frame_pending = true;
    }

    fn output_ref(&self, wl: &wl_output::WlOutput) -> Option<OutputRef> {
        let info = self.outputs.info(wl)?;
        Some(OutputRef {
            wl: wl.clone(),
            name: info.name.clone().unwrap_or_default(),
            description: info.description.clone().unwrap_or_default(),
            logical_size: info.logical_size,
        })
    }
}

impl<A: App> CompositorHandler for Shell<A> {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, wl: &wl_surface::WlSurface, factor: i32) {
        if let Some(i) = self.ctx.index_of_wl(wl) {
            let s = &mut self.ctx.surfaces[i];
            if s.fractional.is_none() {
                s.scale120 = factor.max(1) as u32 * 120;
                s.dirty = true;
            }
        }
    }

    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, wl: &wl_surface::WlSurface, _: u32) {
        if let Some(i) = self.ctx.index_of_wl(wl) {
            let s = &mut self.ctx.surfaces[i];
            s.frame_pending = false;
            if let Some(until) = s.animate_until {
                s.dirty = true;
                if Instant::now() >= until {
                    s.animate_until = None;
                }
            }
        }
    }

    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}

    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl<A: App> OutputHandler for Shell<A> {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, wl: wl_output::WlOutput) {
        if let Some(o) = self.output_ref(&wl) {
            log::info!("output added: {} ({})", o.name, o.description);
            self.known_outputs.push(o.clone());
            self.app.output_added(&mut self.ctx, &o);
        }
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, wl: wl_output::WlOutput) {
        let Some(pos) = self.known_outputs.iter().position(|o| o.wl == wl) else { return };
        let o = self.known_outputs.remove(pos);
        log::info!("output removed: {}", o.name);
        self.app.output_removed(&mut self.ctx, &o);
        self.ctx.surfaces.retain(|s| s.output != wl);
    }
}

impl<A: App> LayerShellHandler for Shell<A> {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        let Some(i) = self.ctx.index_of_wl(layer.wl_surface()) else { return };
        let id = self.ctx.surfaces.remove(i).id;
        self.app.surface_closed(&mut self.ctx, id);
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        cfg: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(i) = self.ctx.index_of_wl(layer.wl_surface()) else { return };
        let s = &mut self.ctx.surfaces[i];
        let (w, h) = cfg.new_size;
        s.size = (if w == 0 { s.size.0.max(1) } else { w }, if h == 0 { s.size.1.max(1) } else { h });
        s.configured = true;
        s.dirty = true;
        // A configure may come while a frame is pending; the new size must still be acked by a commit.
        s.frame_pending = false;
    }
}

impl<A: App> SeatHandler for Shell<A> {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, cap: Capability) {
        if cap == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seats.get_pointer(qh, &seat).ok();
        }
        if cap == Capability::Keyboard && self.keyboard.is_none() {
            let lh = self.ctx.loop_handle.clone();
            let repeat = Box::new(|shell: &mut Self, _: &wl_keyboard::WlKeyboard, e: SctkKeyEvent| shell.key_event(e, true));
            self.keyboard = self.seats.get_keyboard_with_repeat(qh, &seat, None, lh, repeat).ok();
        }
    }

    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, cap: Capability) {
        if cap == Capability::Pointer
            && let Some(p) = self.pointer.take()
        {
            p.release();
        }
        if cap == Capability::Keyboard
            && let Some(k) = self.keyboard.take()
        {
            k.release();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl<A: App> PointerHandler for Shell<A> {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[SctkPointerEvent]) {
        for e in events {
            let Some(i) = self.ctx.index_of_wl(&e.surface) else { continue };
            let kind = match e.kind {
                PointerEventKind::Enter { .. } => PointerKind::Enter,
                PointerEventKind::Leave { .. } => PointerKind::Leave,
                PointerEventKind::Motion { .. } => PointerKind::Motion,
                PointerEventKind::Press { button, .. } => PointerKind::Press(button),
                PointerEventKind::Release { button, .. } => PointerKind::Release(button),
                PointerEventKind::Axis { horizontal, vertical, .. } => {
                    let steps = |a: &smithay_client_toolkit::seat::pointer::AxisScroll| {
                        if a.value120 != 0 {
                            a.value120 as f64 / 120.0
                        } else if a.discrete != 0 {
                            a.discrete as f64
                        } else {
                            a.absolute / 15.0
                        }
                    };
                    PointerKind::Scroll { dx: steps(&horizontal), dy: steps(&vertical) }
                }
            };
            let ev = PointerEvent {
                surface: self.ctx.surfaces[i].id,
                pos: Point { x: e.position.0 as f32, y: e.position.1 as f32 },
                kind,
            };
            self.app.pointer(&mut self.ctx, ev);
        }
    }
}

impl<A: App> Shell<A> {
    fn key_event(&mut self, e: SctkKeyEvent, pressed: bool) {
        let Some(surface) = self.ctx.kbd_focus else { return };
        let ev = KeyEvent { surface, keysym: e.keysym, utf8: e.utf8, mods: self.ctx.mods, pressed };
        self.app.key(&mut self.ctx, ev);
    }
}

impl<A: App> KeyboardHandler for Shell<A> {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, wl: &wl_surface::WlSurface, _: u32, _: &[u32], _: &[Keysym]) {
        let id = self.ctx.index_of_wl(wl).map(|i| self.ctx.surfaces[i].id);
        self.ctx.kbd_focus = id;
        self.app.keyboard_focus(&mut self.ctx, id);
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {
        self.ctx.kbd_focus = None;
        self.app.keyboard_focus(&mut self.ctx, None);
    }

    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, e: SctkKeyEvent) {
        self.key_event(e, true);
    }

    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, e: SctkKeyEvent) {
        self.key_event(e, true);
    }

    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, e: SctkKeyEvent) {
        self.key_event(e, false);
    }

    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, m: Modifiers, _: RawModifiers, _: u32) {
        self.ctx.mods = m;
        if let Some(surface) = self.ctx.kbd_focus {
            self.app.modifiers(&mut self.ctx, surface, m);
        }
    }
}

impl<A: App> ShmHandler for Shell<A> {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.ctx.shm
    }
}

impl<A: App> ProvidesRegistryState for Shell<A> {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

/// User data for protocol objects without events.
pub struct NoEvents;

/// User data for a surface's `wp_fractional_scale_v1`.
pub struct FracData(SurfaceId);

impl<A: App> Dispatch2<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, Shell<A>> for NoEvents {
    fn event(&self, _: &mut Shell<A>, _: &wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, _: wp_fractional_scale_manager_v1::Event, _: &Connection, _: &QueueHandle<Shell<A>>) {}
}

impl<A: App> Dispatch2<wp_viewporter::WpViewporter, Shell<A>> for NoEvents {
    fn event(&self, _: &mut Shell<A>, _: &wp_viewporter::WpViewporter, _: wp_viewporter::Event, _: &Connection, _: &QueueHandle<Shell<A>>) {}
}

impl<A: App> Dispatch2<zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1, Shell<A>> for NoEvents {
    fn event(&self, _: &mut Shell<A>, _: &zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1, _: zwp_idle_inhibit_manager_v1::Event, _: &Connection, _: &QueueHandle<Shell<A>>) {}
}

impl<A: App> Dispatch2<zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1, Shell<A>> for NoEvents {
    fn event(&self, _: &mut Shell<A>, _: &zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1, _: zwp_idle_inhibitor_v1::Event, _: &Connection, _: &QueueHandle<Shell<A>>) {}
}

impl<A: App> Dispatch2<wp_viewport::WpViewport, Shell<A>> for NoEvents {
    fn event(&self, _: &mut Shell<A>, _: &wp_viewport::WpViewport, _: wp_viewport::Event, _: &Connection, _: &QueueHandle<Shell<A>>) {}
}

impl<A: App> Dispatch2<wp_fractional_scale_v1::WpFractionalScaleV1, Shell<A>> for FracData {
    fn event(
        &self,
        shell: &mut Shell<A>,
        _: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<Shell<A>>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && let Some(s) = shell.ctx.surfaces.iter_mut().find(|s| s.id == self.0)
            && s.scale120 != scale
        {
            s.scale120 = scale;
            s.dirty = true;
        }
    }
}

delegate_registry!(@<A: App> Shell<A>);
delegate_dispatch2!(@<A: App> Shell<A>);
