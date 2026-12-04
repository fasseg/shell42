use crate::bar::{self, Action, AudioTarget, BarState, TrayClick};
use services::audio::AudioCmd;
use services::tray::TrayCmd;
use crate::control;
use config::Config;
use hypr::{Client, Event as HyprEvent, Hypr, Monitor, Workspace};
use services::labels::Labels;
use services::sys::{Sampler, SysStats};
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
    Service(services::Update),
}

/// Compositor state as the bar needs it; refreshed from `j/` queries.
#[derive(Default)]
pub struct HyprView {
    pub monitors: Vec<Monitor>,
    pub workspaces: Vec<Workspace>,
    pub clients: Vec<Client>,
}

pub struct ShellApp {
    pub cfg: Config,
    hypr: Hypr,
    pub view: HyprView,
    bars: Vec<BarState>,
    resync_pending: bool,
    sys: SysStats,
    sampler: Sampler,
    labels: Labels,
    power: services::power::PowerState,
    net: services::network::NetState,
    claude: services::claude::Usage,
    smetrics: services::smetrics::Smetrics,
    audio: services::audio::AudioState,
    tray: Vec<services::tray::Item>,
    icons: bar::IconCache,
    _services: Option<services::Services>,
    /// Capture token -> (destination PNG, control reply).
    captures: Vec<(u64, String, std::sync::mpsc::Sender<String>)>,
    _watcher: Option<config::Watcher>,
}

impl ShellApp {
    pub fn new(cfg: Config, hypr: Hypr) -> Self {
        let mut sampler = Sampler::new(cfg.cpu.history);
        sampler.sensor = Some(cfg.temperature.sensor.clone());
        let mut sys = SysStats::default();
        sampler.init(&mut sys);
        Self {
            hypr,
            view: HyprView::default(),
            bars: Vec::new(),
            resync_pending: false,
            sys,
            sampler,
            labels: Labels::load(&config::config_dir()),
            power: Default::default(),
            net: Default::default(),
            claude: Default::default(),
            smetrics: Default::default(),
            audio: Default::default(),
            tray: Vec::new(),
            icons: Default::default(),
            _services: None,
            captures: Vec::new(),
            _watcher: None,
            cfg,
        }
    }

    fn resync(&mut self, ctx: &mut Ctx<Self>) {
        self.resync_pending = false;
        match (self.hypr.monitors(), self.hypr.workspaces(), self.hypr.clients()) {
            (Ok(m), Ok(w), Ok(c)) => {
                self.view.monitors = m;
                self.view.workspaces = w;
                self.view.clients = c;
                self.redraw_bars(ctx);
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => log::warn!("hyprland query: {e}"),
        }
    }

    fn redraw_bars(&self, ctx: &mut Ctx<Self>) {
        for b in &self.bars {
            ctx.redraw(b.surface);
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
            Msg::Service(u) => {
                match u {
                    services::Update::Power(p) => self.power = p,
                    services::Update::Network(n) => self.net = n,
                    services::Update::Claude(c) => self.claude = c,
                    services::Update::Smetrics(s) => self.smetrics = s,
                    services::Update::Tray(t) => self.tray = t,
                    services::Update::Audio(a) => self.audio = a,
                }
                self.redraw_bars(ctx);
            }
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
                self.sampler.sensor = Some(cfg.temperature.sensor.clone());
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

    fn start_sys(&self, ctx: &mut Ctx<Self>) {
        let fast = Duration::from_millis(self.cfg.cpu.fast_ms.max(250));
        let _ = ctx.loop_handle().insert_source(Timer::from_duration(fast), |_, _, shell| {
            let app = &mut shell.app;
            app.sampler.fast(&mut app.sys);
            if app.cfg.bar.items.iter().any(|i| i == "cpu") {
                app.redraw_bars(&mut shell.ctx);
            }
            TimeoutAction::ToDuration(Duration::from_millis(app.cfg.cpu.fast_ms.max(250)))
        });
        let slow = Duration::from_millis(self.cfg.cpu.slow_ms.max(1000));
        let _ = ctx.loop_handle().insert_source(Timer::from_duration(slow), |_, _, shell| {
            let app = &mut shell.app;
            let before = app.sys.temp.map(|t| t.round());
            app.sampler.slow(&mut app.sys);
            if app.sys.temp.map(|t| t.round()) != before {
                app.redraw_bars(&mut shell.ctx);
            }
            TimeoutAction::ToDuration(Duration::from_millis(app.cfg.cpu.slow_ms.max(1000)))
        });
    }

    fn audio_node(&self, target: AudioTarget) -> Option<&services::audio::Node> {
        match target {
            AudioTarget::Sink => self.audio.sink(),
            AudioTarget::Source => self.audio.source(),
        }
    }

    /// `at` = screen coordinates of the click (hint for tray items).
    fn act(&mut self, action: &Action, at: (i32, i32)) {
        let res = match action {
            Action::FocusWorkspace(id) => self.hypr.dispatch(&format!("hl.dsp.focus({{ workspace = {id} }})")),
            Action::Popup(name) => {
                log::info!("popup {name}: not implemented yet (M2)");
                Ok(())
            }
            Action::WindowMenu(ws) => {
                log::info!("window menu for workspace {ws}: not implemented yet (M2)");
                Ok(())
            }
            Action::ToggleMute(target) => {
                if let (Some(s), Some(n)) = (&self._services, self.audio_node(*target)) {
                    s.audio(AudioCmd::ToggleMute { id: n.id });
                }
                Ok(())
            }
            Action::Tray { address, click } => {
                let (x, y) = at;
                let address = address.clone();
                if let Some(s) = &self._services {
                    match click {
                        TrayClick::Activate => s.tray(TrayCmd::Activate { address, x, y }),
                        TrayClick::Secondary => s.tray(TrayCmd::Secondary { address, x, y }),
                        TrayClick::Menu => log::info!("tray menu: not implemented yet (M2)"),
                    }
                }
                Ok(())
            }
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
        self.start_sys(ctx);

        let svc_tx = tx.clone();
        match services::Services::start(&self.cfg, move |u| {
            let _ = svc_tx.send(Msg::Service(u));
        }) {
            Ok(s) => self._services = Some(s),
            Err(e) => log::error!("services: {e}"),
        }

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
            let model = bar::Model {
                cfg: &self.cfg,
                view: &self.view,
                sys: &self.sys,
                labels: &self.labels,
                power: &self.power,
                net: &self.net,
                claude: &self.claude,
                smetrics: &self.smetrics,
                audio: &self.audio,
                tray: &self.tray,
                icons: &self.icons,
                icon_theme: Some(self.cfg.general.icon_theme.as_str()).filter(|t| *t != "auto"),
            };
            bar::paint(b, &model, text, canvas);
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
        match ev.kind {
            PointerKind::Press(button) => {
                let Some(hit) = hovered.map(|i| &b.hits[i]) else { return };
                let action = match button {
                    ui::button::LEFT => Some(hit.action.clone()),
                    ui::button::RIGHT => hit.right.clone(),
                    ui::button::MIDDLE => hit.middle.clone(),
                    _ => None,
                };
                let origin = self
                    .view
                    .monitors
                    .iter()
                    .find(|m| m.name == b.output.name)
                    .map_or((0, 0), |m| (m.x, m.y));
                let at = (origin.0 + ev.pos.x as i32, origin.1 + ev.pos.y as i32);
                if let Some(a) = action {
                    self.act(&a, at);
                }
            }
            // Scrolling over the window buttons walks this monitor's workspaces.
            PointerKind::Scroll { dy, .. } if dy.abs() >= 0.5 && hovered.is_some_and(|i| b.hits[i].workspace.is_some()) => {
                let dir = if dy > 0.0 { "m+1" } else { "m-1" };
                if let Err(e) = self.hypr.dispatch(&format!("hl.dsp.focus({{ workspace = \"{dir}\" }})")) {
                    log::warn!("scroll: {e}");
                }
            }
            PointerKind::Scroll { dy, .. } if dy.abs() >= 0.5 => {
                let Some(target) = hovered.and_then(|i| b.hits[i].audio) else { return };
                let (Some(s), Some(n)) = (&self._services, self.audio_node(target)) else { return };
                let step = self.cfg.volume.scroll_step.max(1) as i32;
                let percent = if dy > 0.0 { -step } else { step };
                s.audio(AudioCmd::Step { id: n.id, percent, limit: self.cfg.volume.max as f32 / 100.0 });
            }
            _ => {}
        }
    }

    fn surface_closed(&mut self, _ctx: &mut Ctx<Self>, id: SurfaceId) {
        self.bars.retain(|b| b.surface != id);
    }
}
