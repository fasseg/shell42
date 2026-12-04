use crate::bar::{self, Action, BarState};
use crate::control;
use config::Config;
use hypr::{Event as HyprEvent, Hypr, Monitor, Workspace};
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::time::Duration;
use ui::calloop::channel::{self, Sender};
use ui::calloop::timer::{TimeoutAction, Timer};
use ui::{App, Ctx, OutputRef, PointerEvent, PointerKind, SurfaceId, TextEngine};

/// Everything that reaches the UI thread from elsewhere.
pub enum Msg {
    Hypr(HyprEvent),
    HyprConnected,
    ConfigChanged,
    Control(control::Request),
}

/// Compositor state as the bar needs it; refreshed from `j/` queries.
#[derive(Default)]
pub struct HyprView {
    pub monitors: Vec<Monitor>,
    pub workspaces: Vec<Workspace>,
}

pub struct ShellApp {
    pub cfg: Config,
    hypr: Hypr,
    pub view: HyprView,
    bars: Vec<BarState>,
    resync_pending: bool,
    /// Capture token -> (destination PNG, control reply).
    captures: Vec<(u64, String, std::sync::mpsc::Sender<String>)>,
    _watcher: Option<config::Watcher>,
}

impl ShellApp {
    pub fn new(cfg: Config, hypr: Hypr) -> Self {
        Self { cfg, hypr, view: HyprView::default(), bars: Vec::new(), resync_pending: false, captures: Vec::new(), _watcher: None }
    }

    fn resync(&mut self, ctx: &mut Ctx<Self>) {
        self.resync_pending = false;
        match (self.hypr.monitors(), self.hypr.workspaces()) {
            (Ok(m), Ok(w)) => {
                self.view.monitors = m;
                self.view.workspaces = w;
                for b in &self.bars {
                    ctx.redraw(b.surface);
                }
            }
            (Err(e), _) | (_, Err(e)) => log::warn!("hyprland query: {e}"),
        }
    }

    /// Coalesces bursts of compositor events into one query round.
    fn schedule_resync(&mut self, ctx: &mut Ctx<Self>) {
        if self.resync_pending {
            return;
        }
        self.resync_pending = true;
        let timer = Timer::from_duration(Duration::from_millis(25));
        let _ = ctx.loop_handle().insert_source(timer, |_, _, shell| {
            shell.app.resync(&mut shell.ctx);
            TimeoutAction::Drop
        });
    }

    fn handle(&mut self, ctx: &mut Ctx<Self>, msg: Msg) {
        match msg {
            Msg::HyprConnected => self.schedule_resync(ctx),
            Msg::Hypr(ev) => match ev {
                HyprEvent::Other { .. } | HyprEvent::ActiveWindow { .. } => {}
                _ => self.schedule_resync(ctx),
            },
            Msg::ConfigChanged => self.reload(ctx),
            Msg::Control(req) => {
                // `capture` replies asynchronously once the frame arrives.
                if let Some(rest) = req.cmd.strip_prefix("capture ") {
                    let mut it = rest.split_whitespace();
                    match (it.next(), it.next()) {
                        (Some(addr), Some(path)) => match ctx.capture_window(addr, false) {
                            Some(token) => self.captures.push((token, path.to_owned(), req.reply)),
                            None => drop(req.reply.send("error: capture unavailable".into())),
                        },
                        _ => drop(req.reply.send("error: usage: capture <0xaddress> <file.png>".into())),
                    }
                    return;
                }
                let reply = self.command(ctx, &req.cmd);
                let _ = req.reply.send(reply);
            }
        }
    }

    fn command(&mut self, ctx: &mut Ctx<Self>, cmd: &str) -> String {
        match cmd.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["ping"] => "pong".into(),
            ["reload"] => {
                self.reload(ctx);
                "ok".into()
            }
            ["quit"] => {
                ctx.exit();
                "ok".into()
            }
            _ => format!("error: unknown command {cmd:?}"),
        }
    }

    fn reload(&mut self, ctx: &mut Ctx<Self>) {
        match Config::load(&config::config_path()) {
            Ok(cfg) if cfg == self.cfg => {}
            Ok(cfg) => {
                log::info!("config reloaded");
                let geometry_changed = cfg.bar.position != self.cfg.bar.position
                    || cfg.bar.height != self.cfg.bar.height
                    || cfg.bar.outputs != self.cfg.bar.outputs;
                self.cfg = cfg;
                if geometry_changed {
                    let outputs: Vec<OutputRef> = self.bars.drain(..).map(|b| {
                        ctx.destroy(b.surface);
                        b.output
                    }).collect();
                    for o in &outputs {
                        self.output_added(ctx, o);
                    }
                }
                ctx.redraw_all();
            }
            Err(e) => log::error!("{e}; keeping previous config"),
        }
    }

    fn start_hypr_events(&self, tx: Sender<Msg>) {
        let path = self.hypr.event_socket();
        std::thread::Builder::new()
            .name("hypr-events".into())
            .spawn(move || {
                let mut backoff = Duration::from_secs(1);
                loop {
                    match UnixStream::connect(&path) {
                        Ok(s) => {
                            backoff = Duration::from_secs(1);
                            if tx.send(Msg::HyprConnected).is_err() {
                                return;
                            }
                            for line in BufReader::new(s).lines() {
                                let Ok(line) = line else { break };
                                if let Some(ev) = hypr::parse_event(&line)
                                    && tx.send(Msg::Hypr(ev)).is_err()
                                {
                                    return;
                                }
                            }
                            log::warn!("hyprland event socket closed");
                        }
                        Err(e) => log::warn!("hyprland event socket: {e}"),
                    }
                    std::thread::sleep(backoff);
                    backoff = (backoff * 2).min(Duration::from_secs(30));
                }
            })
            .expect("spawn hypr event thread");
    }

    fn start_clock(&self, ctx: &mut Ctx<Self>) {
        fn until_next(with_seconds: bool) -> Duration {
            let now = chrono::Local::now();
            let ms = chrono::Timelike::nanosecond(&now) as u64 / 1_000_000;
            let secs = chrono::Timelike::second(&now) as u64;
            let left = if with_seconds { 1000 - ms } else { (60 - secs) * 1000 - ms };
            Duration::from_millis(left.max(1) + 5)
        }
        let timer = Timer::from_duration(until_next(self.cfg.clock.format.contains("%S")));
        let _ = ctx.loop_handle().insert_source(timer, |_, _, shell| {
            for b in &shell.app.bars {
                shell.ctx.redraw(b.surface);
            }
            TimeoutAction::ToDuration(until_next(shell.app.cfg.clock.format.contains("%S")))
        });
    }

    fn act(&mut self, action: &Action) {
        let res = match action {
            Action::FocusWorkspace(id) => self.hypr.dispatch(&format!("hl.dsp.focus({{ workspace = {id} }})")),
        };
        if let Err(e) = res {
            log::warn!("{action:?}: {e}");
        }
    }
}

/// Global shortcuts registered with Hyprland as `shell42:<id>`.
pub const SHORTCUTS: &[(&str, &str)] = &[
    ("launcher", "Open the application launcher"),
    ("passmenu", "Open the password picker"),
    ("clipboard", "Open clipboard history"),
    ("overview", "Toggle the workspace overview"),
    ("switcher", "Alt+Tab workspace switcher"),
    ("notifications", "Toggle the notification center"),
];

impl App for ShellApp {
    fn shortcut(&mut self, _ctx: &mut Ctx<Self>, name: &str, pressed: bool) {
        log::info!("shortcut shell42:{name} {}", if pressed { "pressed" } else { "released" });
    }

    fn captured(&mut self, _ctx: &mut Ctx<Self>, token: u64, frame: Option<ui::Pixmap>) {
        let Some(i) = self.captures.iter().position(|c| c.0 == token) else { return };
        let (_, path, reply) = self.captures.remove(i);
        let msg = match frame {
            Some(pm) => match pm.save_png(&path) {
                Ok(()) => format!("{}x{} -> {path}", pm.width(), pm.height()),
                Err(e) => format!("error: {e}"),
            },
            None => "error: capture failed".into(),
        };
        let _ = reply.send(msg);
    }

    fn init(&mut self, ctx: &mut Ctx<Self>) {
        for (id, desc) in SHORTCUTS {
            if !ctx.register_shortcut(id, desc) {
                log::warn!("global shortcuts unavailable");
                break;
            }
        }
        let (tx, rx) = channel::channel::<Msg>();
        let _ = ctx.loop_handle().insert_source(rx, |ev, _, shell| {
            if let channel::Event::Msg(msg) = ev {
                shell.app.handle(&mut shell.ctx, msg);
            }
        });
        self.start_hypr_events(tx.clone());
        self.start_clock(ctx);

        let ctl = tx.clone();
        if let Err(e) = control::serve(move |req| {
            let _ = ctl.send(Msg::Control(req));
        }) {
            log::error!("control socket: {e}");
        }

        let cfg_tx = tx;
        match config::watch(&config::config_path(), Duration::from_millis(200), move || {
            let _ = cfg_tx.send(Msg::ConfigChanged);
        }) {
            Ok(w) => self._watcher = Some(w),
            Err(e) => log::warn!("config watch: {e}"),
        }
    }

    fn output_added(&mut self, ctx: &mut Ctx<Self>, output: &OutputRef) {
        if !self.cfg.bar.on_output(&output.name) {
            return;
        }
        let surface = ctx.create_layer(output, &bar::layer_spec(&self.cfg));
        self.bars.push(BarState::new(surface, output.clone()));
    }

    fn output_removed(&mut self, _ctx: &mut Ctx<Self>, output: &OutputRef) {
        self.bars.retain(|b| b.output.wl != output.wl);
    }

    fn draw(&mut self, text: &mut TextEngine, id: SurfaceId, canvas: &mut ui::Canvas) {
        if let Some(b) = self.bars.iter_mut().find(|b| b.surface == id) {
            bar::paint(b, &self.cfg, &self.view, text, canvas);
        }
    }

    fn pointer(&mut self, ctx: &mut Ctx<Self>, ev: PointerEvent) {
        let Some(b) = self.bars.iter_mut().find(|b| b.surface == ev.surface) else { return };
        let hovered = match ev.kind {
            PointerKind::Leave => None,
            _ => b.hit(ev.pos),
        };
        if hovered != b.hovered {
            b.hovered = hovered;
            ctx.redraw(b.surface);
        }
        if let PointerKind::Press(ui::button::LEFT) = ev.kind
            && let Some(i) = hovered
        {
            let action = b.hits[i].1.clone();
            self.act(&action);
        }
    }

    fn surface_closed(&mut self, _ctx: &mut Ctx<Self>, id: SurfaceId) {
        self.bars.retain(|b| b.surface != id);
    }
}
