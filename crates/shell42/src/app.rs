use crate::bar::{self, Action, AudioTarget, BarState, TrayClick};
use crate::control;
use crate::popup::{self, Confirm, Kind, PAction};
use services::audio::AudioCmd;
use services::network::NetCmd;
use services::tray::TrayCmd;
use config::Config;
use hypr::{Client, Event as HyprEvent, Hypr, Monitor, Workspace};
use services::labels::Labels;
use services::sys::{Sampler, SysStats};
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};
use ui::calloop::channel::{self, Sender};
use ui::calloop::timer::{TimeoutAction, Timer};
use ui::{App, Ctx, KeyEvent, Keysym, OutputRef, PointerEvent, PointerKind, Rect, SurfaceId, TextEngine};

/// Read-only model for bar/popup painting, borrowed field by field so `self.popup` stays free.
macro_rules! model {
    ($s:ident, $join:expr) => {
        bar::Model {
            cfg: &$s.cfg,
            view: &$s.view,
            sys: &$s.sys,
            labels: &$s.labels,
            power: &$s.power,
            net: &$s.net,
            claude: &$s.claude,
            smetrics: &$s.smetrics,
            audio: &$s.audio,
            logi: &$s.logi,
            bt: &$s.bt,
            profiles: &$s.profiles,
            tlp: &$s.tlp,
            idle: $s.idle,
            recent: &$s.recent,
            clip: &$s.clip,
            pass: &$s.pass_entries,
            notif: &$s.history,
            notif_images: &$s.notif_images,
            tray: &$s.tray,
            apps: &$s.apps,
            icons: &$s.icons,
            icon_theme: Some($s.cfg.general.icon_theme.as_str()).filter(|t| *t != "auto"),
            join: $join,
        }
    };
}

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
    logi: services::logi::LogiState,
    bt: services::bluetooth::BtState,
    profiles: services::profiles::Profiles,
    tlp: services::tlp::Tlp,
    /// Idle inhibitor on (held by the first bar's surface).
    idle: bool,
    osd: Option<crate::osd::Osd>,
    osd_serial: u64,
    /// Every output (bars may be disabled on some); OSDs go to the focused one.
    outputs: Vec<OutputRef>,
    recent: Vec<String>,
    clip: Vec<services::clipboard::Entry>,
    pass_entries: Vec<String>,
    /// Notification history, oldest first.
    history: Vec<services::notify::Notif>,
    notif_images: std::collections::HashMap<u32, std::rc::Rc<ui::Pixmap>>,
    stack: Option<crate::notifications::Stack>,
    notif_serial: u64,
    history_save_pending: bool,
    /// Last battery alert level (0 none, 1 warn, 2 crit) and temperature alert state.
    battery_alert: u8,
    temp_alert: bool,
    internal_next: u32,
    thumbs: crate::overview::Thumbs,
    /// Capture token -> window address (in flight).
    thumb_reqs: std::collections::HashMap<u64, String>,
    /// Windows waiting for a capture slot.
    thumb_queue: std::collections::VecDeque<String>,
    /// Lazily loaded (outer None = not tried yet).
    wallpaper: Option<Option<std::rc::Rc<ui::Pixmap>>>,
    overview: Option<crate::overview::Overview>,
    switcher: Option<crate::switcher::Switcher>,
    switch_serial: u64,
    /// Workspace ids, most recently focused first.
    mru: Vec<i64>,
    /// Secret prompts waiting behind the open one.
    secrets: std::collections::VecDeque<services::nm_agent::SecretRequest>,
    tray: Vec<services::tray::Item>,
    apps: Vec<services::apps::App>,
    icons: bar::IconCache,
    _services: Option<services::Services>,
    /// Capture token -> (destination PNG, control reply).
    captures: Vec<(u64, String, std::sync::mpsc::Sender<String>)>,
    _watcher: Option<config::Watcher>,
    popup: Option<popup::Open>,
    popup_gen: u64,
    tooltip: Option<crate::tooltip::Tooltip>,
}

impl ShellApp {
    pub fn new(cfg: Config, hypr: Hypr) -> Self {
        let mut sampler = Sampler::new(cfg.cpu.history);
        sampler.sensor = Some(cfg.temperature.sensor.clone());
        let mut sys = SysStats::default();
        sampler.init(&mut sys);
        // Restored entries' senders are gone: move them to the internal id range so new
        // D-Bus ids (which restart at 1) never collide with them.
        let mut history = crate::notifications::load_history();
        history.retain(|n| !crate::notifications::is_muted(n, &cfg.notifications.muted));
        let mut internal_next = crate::notifications::INTERNAL_BASE;
        for n in &mut history {
            internal_next += 1;
            n.id = internal_next;
        }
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
            logi: Default::default(),
            bt: Default::default(),
            profiles: Default::default(),
            tlp: Default::default(),
            idle: cfg.power.idle_inhibit_default,
            secrets: Default::default(),
            thumbs: Default::default(),
            thumb_reqs: Default::default(),
            thumb_queue: Default::default(),
            wallpaper: None,
            overview: None,
            switcher: None,
            switch_serial: 0,
            mru: Vec::new(),
            osd: None,
            osd_serial: 0,
            outputs: Vec::new(),
            recent: popup::picker::load_recent(),
            clip: Vec::new(),
            pass_entries: Vec::new(),
            history,
            notif_images: Default::default(),
            stack: None,
            notif_serial: 0,
            history_save_pending: false,
            battery_alert: 0,
            temp_alert: false,
            internal_next,
            tray: Vec::new(),
            apps: Vec::new(),
            icons: Default::default(),
            _services: None,
            captures: Vec::new(),
            _watcher: None,
            popup: None,
            popup_gen: 0,
            tooltip: None,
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
                self.track_mru();
                self.thumbs.retain(|a, _| self.view.clients.iter().any(|c| &c.address == a));
                self.redraw_views(ctx);
                self.redraw_bars(ctx);
                self.refresh_popup(ctx);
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
                // Focus changes move the window-button highlight, so they resync too.
                HyprEvent::Other { .. } => {}
                _ => self.schedule_resync(ctx),
            },
            Msg::ConfigChanged => self.reload(ctx),
            Msg::Service(u) => {
                match u {
                    services::Update::Power(p) => {
                        self.power = p;
                        self.check_battery(ctx);
                    }
                    services::Update::Notify(n) => {
                        self.on_notify(ctx, n);
                        return;
                    }
                    services::Update::NotifyClose(id) => {
                        self.notif_remove(ctx, id, None);
                        return;
                    }
                    services::Update::Network(n) => self.net = n,
                    services::Update::Claude(c) => self.claude = c,
                    services::Update::Smetrics(s) => self.smetrics = s,
                    services::Update::Tray(t) => self.tray = t,
                    services::Update::Audio(a) => {
                        let change = crate::osd::audio_change(&self.audio, &a);
                        self.audio = a;
                        // The volume popup shows the levels itself; mapping the OSD over it steals its next click.
                        let in_popup = self.popup.as_ref().is_some_and(|o| o.kind == Kind::Volume);
                        if let Some(k) = change.filter(|_| !in_popup) {
                            self.osd_audio(ctx, k);
                        }
                    }
                    services::Update::Clipboard(c) => self.clip = c,
                    services::Update::Logi(l) => self.logi = l,
                    services::Update::Bluetooth(b) => self.bt = b,
                    services::Update::Profiles(p) => self.profiles = p,
                    services::Update::Tlp(t) => self.tlp = t,
                    services::Update::TlpFailed(e) => {
                        self.notify_internal(ctx, crate::notifications::APP_SHELL, "TLP change failed", &e, false);
                        return;
                    }
                    services::Update::Secret(r) => {
                        self.secrets.push_back(r);
                        self.next_secret(ctx);
                        return;
                    }
                    services::Update::SecretDone(id) => {
                        self.secrets.retain(|r| r.id != id);
                        if self.popup.as_ref().is_some_and(|o| matches!(&o.kind, Kind::Secret(r) if r.id == id)) {
                            self.destroy_popup(ctx);
                        }
                        return;
                    }
                }
                self.redraw_bars(ctx);
                self.refresh_popup(ctx);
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
            ["launcher"] => self.toggle_picker(ctx, Kind::Launcher),
            ["passmenu"] => self.toggle_picker(ctx, Kind::Pass),
            ["settings"] => self.toggle_picker(ctx, Kind::Prefs),
            ["themes"] => config::theme::list().iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join("\n"),
            ["theme"] => self.cfg.theme.name.clone(),
            ["theme", name] => self.set_theme(ctx, name),
            ["clipboard"] => self.toggle_picker(ctx, Kind::Clipboard),
            ["clipboard", "wipe"] => {
                if let Some(s) = &self._services {
                    s.runtime().spawn(async {
                        if let Err(e) = services::clipboard::wipe().await {
                            log::warn!("cliphist wipe: {e}");
                        }
                    });
                }
                "ok".into()
            }
            ["osd", "volume"] => {
                self.osd_audio(ctx, crate::osd::Kind::Volume);
                "ok".into()
            }
            ["osd", "mic"] => {
                self.osd_audio(ctx, crate::osd::Kind::Mic);
                "ok".into()
            }
            ["osd", "brightness"] => match services::brightness::read() {
                Some(b) => {
                    self.show_osd(ctx, crate::osd::Shown { kind: crate::osd::Kind::Brightness, value: b.frac(), muted: false, mic_muted: false });
                    "ok".into()
                }
                None => "error: no backlight".into(),
            },
            ["osd", "capslock"] => {
                // The LED follows the key press shortly; read it after a moment.
                let _ = ctx.loop_handle().insert_source(Timer::from_duration(Duration::from_millis(60)), |_, _, shell| {
                    if let Some(on) = crate::osd::capslock() {
                        let s = crate::osd::Shown { kind: crate::osd::Kind::CapsLock, value: if on { 1.0 } else { 0.0 }, muted: false, mic_muted: false };
                        shell.app.show_osd(&mut shell.ctx, s);
                    }
                    TimeoutAction::Drop
                });
                "ok".into()
            }
            ["brightness", arg] => self.brightness(ctx, arg),
            ["notifications"] => {
                if self.popup.as_ref().is_some_and(|o| o.kind == Kind::Notifications && o.closing.is_none()) {
                    self.close_popup(ctx);
                    return "ok".into();
                }
                self.command(ctx, "popup notifications")
            }
            ["dnd", rest @ ..] => {
                let on = match rest {
                    ["on"] => true,
                    ["off"] => false,
                    [] | ["toggle"] => !self.cfg.notifications.dnd,
                    _ => return "error: usage: dnd [on|off|toggle]".into(),
                };
                self.set_dnd(ctx, on);
                (if on { "on" } else { "off" }).into()
            }
            ["notify-clear"] => {
                self.notif_clear(ctx);
                "ok".into()
            }
            ["overview"] => {
                self.overview_toggle(ctx);
                "ok".into()
            }
            ["switcher"] => {
                self.switcher_step(ctx, 1, false);
                "ok".into()
            }
            ["idle", rest @ ..] => {
                let on = match rest {
                    ["on"] => true,
                    ["off"] => false,
                    [] | ["toggle"] => !self.idle,
                    _ => return "error: usage: idle [on|off|toggle]".into(),
                };
                self.set_idle(ctx, on);
                (if on { "on" } else { "off" }).into()
            }
            ["popup", "close"] => {
                self.close_popup(ctx);
                "ok".into()
            }
            ["popup", name, rest @ ..] => {
                let Some(kind) = Kind::from_name(name) else { return format!("error: unknown popup {name:?}") };
                let output = rest.first().map(|s| s.to_string()).or_else(|| self.view.monitors.iter().find(|m| m.focused).map(|m| m.name.clone()));
                let Some(bi) = self.bars.iter().position(|b| Some(&b.output.name) == output.as_ref()).or(if self.bars.is_empty() { None } else { Some(0) }) else {
                    return "error: no bar".into();
                };
                let want = Action::Popup(kind.clone());
                let anchor = self.bars[bi].hits.iter().find(|h| h.action == want || h.right.as_ref() == Some(&want)).map(|h| h.pill);
                let anchor = anchor.unwrap_or_else(|| Rect::new(0.0, 8.0, 36.0, 36.0));
                self.toggle_popup(ctx, bi, kind, anchor);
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
                    || cfg.bar.height() != self.cfg.bar.height()
                    || cfg.bar.outputs != self.cfg.bar.outputs;
                self.sampler.sensor = Some(cfg.temperature.sensor.clone());
                self.cfg = cfg;
                // Apps muted in the file or the settings dialog leave the history too.
                let n = self.history.len();
                let muted = &self.cfg.notifications.muted;
                self.history.retain(|h| !crate::notifications::is_muted(h, muted));
                if self.history.len() != n {
                    let hist = &self.history;
                    if let Some(s) = self.stack.as_mut() {
                        s.popups.retain(|p| hist.iter().any(|h| h.id == p.id));
                    }
                    self.stack_refresh(ctx);
                    self.history_changed(ctx);
                }
                if geometry_changed {
                    let outputs: Vec<OutputRef> = self.bars.drain(..).map(|b| {
                        ctx.destroy(b.surface);
                        b.output
                    }).collect();
                    for o in &outputs {
                        self.output_added(ctx, o);
                    }
                    if let Some(p) = self.popup.as_mut()
                        && let Some(b) = self.bars.iter().find(|b| b.output.name == p.output)
                    {
                        p.bar = b.surface;
                    }
                }
                ctx.redraw_all();
            }
            Err(e) => {
                log::error!("{e}; keeping previous config");
                self.notify_internal(ctx, crate::notifications::APP_SHELL, "Config error, keeping the previous one", &e.to_string(), false);
            }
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
            if app.popup.as_ref().is_some_and(|o| matches!(o.kind, Kind::Cpu | Kind::Temperature)) {
                app.refresh_popup(&mut shell.ctx);
            }
            TimeoutAction::ToDuration(Duration::from_millis(app.cfg.cpu.fast_ms.max(250)))
        });
        let slow = Duration::from_millis(self.cfg.cpu.slow_ms.max(1000));
        let _ = ctx.loop_handle().insert_source(Timer::from_duration(slow), |_, _, shell| {
            let app = &mut shell.app;
            let before = app.sys.temp.map(|t| t.round());
            app.sampler.slow(&mut app.sys);
            app.check_temperature(&mut shell.ctx);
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

    /// `at` = screen coordinates of the click (hint for tray items); `bar`/`anchor` = origin.
    fn act(&mut self, ctx: &mut Ctx<Self>, action: &Action, at: (i32, i32), bar: usize, anchor: Rect) {
        let res = match action {
            Action::FocusWindow(addr) => self.hypr.eval(&focus_flash_lua(addr, self.cfg.theme.fg)),
            Action::Popup(kind) => {
                self.toggle_popup(ctx, bar, kind.clone(), anchor);
                Ok(())
            }
            Action::ToggleIdle => {
                self.set_idle(ctx, !self.idle);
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
                        TrayClick::Menu => self.toggle_popup(ctx, bar, Kind::Tray(address), anchor),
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

/// Hands freed capture frames back to the OS (glibc keeps large freed chunks otherwise).
fn trim_heap() {
    // SAFETY: malloc_trim has no preconditions; it only releases free heap memory.
    unsafe {
        libc::malloc_trim(0);
    }
}

const FLASH_MS: u32 = 400;

/// Focuses a window without warping the cursor (`cursor.no_warps` is held only around the
/// dispatch), then lights its border up in `color` for `FLASH_MS`.
fn focus_flash_lua(addr: &str, color: config::Color) -> String {
    let w = hypr::lua_str(&format!("address:{addr}"));
    let col = hypr::lua_str(&format!("rgba({:02x}{:02x}{:02x}ff)", color.r, color.g, color.b));
    let prop = |v: &str| format!("hl.dispatch(hl.dsp.window.set_prop({{ window = {w}, prop = \"active_border_color\", value = {v} }}))");
    format!(
        "local nw = hl.get_config(\"cursor.no_warps\") \
         hl.config({{ cursor = {{ no_warps = true }} }}) \
         hl.dispatch(hl.dsp.focus({{ window = {w} }})) \
         hl.config({{ cursor = {{ no_warps = nw == true }} }}) \
         {} \
         hl.timer(function() {} end, {{ timeout = {FLASH_MS}, type = \"oneshot\" }})",
        prop(&col),
        prop("\"unset\""),
    )
}

/// `hl.monitor` merges into the existing rule, so only `disabled` changes.
fn monitor_lua(name: &str, off: bool) -> String {
    format!("hl.monitor({{ output = {}, disabled = {off} }})", hypr::lua_str(name))
}

/// Shows/hides a bar item; a re-shown item goes back to its default position.
pub fn toggle_item(items: &[String], key: &str) -> Vec<String> {
    if items.iter().any(|i| i == key) {
        return items.iter().filter(|i| *i != key).cloned().collect();
    }
    let order = config::DEFAULT_ITEMS;
    let rank = |k: &str| order.iter().position(|d| *d == k).unwrap_or(usize::MAX);
    let mut out = items.to_vec();
    let pos = out.iter().position(|i| rank(i) > rank(key)).unwrap_or(out.len());
    out.insert(pos, key.to_owned());
    out
}

impl ShellApp {
    fn rearrange(&self, output: &str) -> hypr::Result<()> {
        let rules: serde_json::Value = self.hypr.query("workspacerules")?;
        let monitors: Vec<hypr::Monitor> = self.hypr.query("monitors")?;
        let clients: Vec<hypr::Client> = self.hypr.query("clients")?;
        let Some(mon) = monitors.iter().find(|m| m.name == output) else { return Ok(()) };
        match crate::rearrange::plan(&rules, mon, &clients) {
            Some(lua) => self.hypr.eval(&lua),
            None => Ok(()),
        }
    }

    /// Hyprland sends no event for scale/enable changes; re-query shortly after.
    fn schedule_monitor_refresh(&mut self, ctx: &mut Ctx<Self>) {
        let _ = ctx.loop_handle().insert_source(Timer::from_duration(Duration::from_millis(500)), |_, _, shell| {
            shell.app.resync(&mut shell.ctx);
            TimeoutAction::Drop
        });
    }

    fn anim(&self) -> Duration {
        Duration::from_millis(self.cfg.theme.anim_ms as u64)
    }

    fn toggle_popup(&mut self, ctx: &mut Ctx<Self>, bar: usize, kind: Kind, anchor: Rect) {
        let same = self.popup.as_ref().is_some_and(|o| o.kind == kind && o.closing.is_none() && Some(o.bar) == self.bars.get(bar).map(|b| b.surface));
        if same {
            self.close_popup(ctx);
        } else {
            self.open_popup(ctx, bar, kind, anchor);
        }
    }

    fn hide_tooltip(&mut self, ctx: &mut Ctx<Self>) {
        if let Some(t) = self.tooltip.take()
            && let Some(s) = t.surface
        {
            ctx.destroy(s);
        }
    }

    /// Tracks the hovered pill; shows its tooltip after a delay.
    fn hover_tooltip(&mut self, ctx: &mut Ctx<Self>, bar: SurfaceId, hit: Option<(bar::Tip, Rect)>) {
        let same = match (&self.tooltip, &hit) {
            (Some(t), Some((tip, r))) => t.bar == bar && t.tip == *tip && t.anchor == *r,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.hide_tooltip(ctx);
        let Some((tip, anchor)) = hit else { return };
        if self.popup.is_some() {
            return;
        }
        self.popup_gen += 1;
        let serial = self.popup_gen;
        self.tooltip = Some(crate::tooltip::Tooltip { bar, anchor, tip, serial, surface: None });
        let delay = Timer::from_duration(Duration::from_millis(crate::tooltip::DELAY_MS));
        let _ = ctx.loop_handle().insert_source(delay, move |_, _, shell| {
            shell.app.show_tooltip(&mut shell.ctx, serial);
            TimeoutAction::Drop
        });
    }

    fn show_tooltip(&mut self, ctx: &mut Ctx<Self>, serial: u64) {
        if self.popup.is_some() {
            return;
        }
        let Some(t) = self.tooltip.as_ref().filter(|t| t.serial == serial && t.surface.is_none()) else { return };
        let (bar_s, anchor, tip) = (t.bar, t.anchor, t.tip.clone());
        let Some(b) = self.bars.iter().find(|b| b.surface == bar_s) else { return };
        let output = b.output.clone();
        let Some(((bw, _), _)) = ctx.geometry(bar_s) else { return };
        let m = model!(self, None);
        if crate::tooltip::text(&tip, &m).is_empty() {
            return;
        }
        let (w, h) = crate::tooltip::size(&tip, &m, &mut ctx.text);
        let x = popup::place_x(anchor, w, bw as f32, None);
        let s = ctx.create_layer(&output, &crate::tooltip::spec(&self.cfg, x, w, h));
        if let Some(t) = self.tooltip.as_mut() {
            t.surface = Some(s);
        }
        if tip == bar::Tip::Clock {
            let tick = Timer::from_duration(Duration::from_secs(1));
            let _ = ctx.loop_handle().insert_source(tick, move |_, _, shell| match shell.app.tooltip.as_ref().filter(|t| t.serial == serial) {
                Some(t) => {
                    if let Some(s) = t.surface {
                        shell.ctx.redraw(s);
                    }
                    TimeoutAction::ToDuration(Duration::from_secs(1))
                }
                None => TimeoutAction::Drop,
            });
        }
    }

    fn open_popup(&mut self, ctx: &mut Ctx<Self>, bar: usize, kind: Kind, anchor: Rect) {
        self.hide_tooltip(ctx);
        self.destroy_popup(ctx);
        let Some(b) = self.bars.get(bar) else { return };
        let (output, surface) = (b.output.clone(), b.surface);
        let Some(((bw, _), _)) = ctx.geometry(surface) else { return };
        let out_h = self
            .view
            .monitors
            .iter()
            .find(|m| m.name == output.name)
            .map(|m| m.height as f32 / m.scale as f32)
            .or(output.logical_size.map(|s| s.1 as f32))
            .unwrap_or(1080.0);
        self.popup_gen += 1;
        match kind {
            // Smetrics: offers smetrics-gui only if its desktop entry exists.
            Kind::AppMenu | Kind::Smetrics => self.apps = services::apps::scan(),
            Kind::Claude => {
                if let Some(s) = &self._services {
                    s.claude_refresh(false);
                }
            }
            Kind::Battery => {
                if let Some(s) = &self._services {
                    s.logi_refresh();
                }
            }
            Kind::Launcher => self.apps = services::apps::scan(),
            Kind::Clipboard => {
                self.clip.clear();
                if let Some(s) = &self._services {
                    s.clipboard_list(self.cfg.clipboard.max_items);
                }
            }
            Kind::Pass => self.pass_entries = services::pass::entries(&services::pass::store_dir(&self.cfg.pass.store)),
            Kind::Network => {
                if let Some(s) = &self._services {
                    s.network_watch(true);
                    s.network(NetCmd::Scan);
                }
            }
            _ => {}
        }
        // The bar element the popup came from becomes its folder tab.
        let tab = match &kind {
            Kind::WindowMenu(addr) => Some(popup::TabSrc::Window(addr.clone())),
            _ => b.hits.iter().find(|h| h.pill == anchor).and_then(|h| h.item.clone()).map(popup::TabSrc::Item),
        };
        let m = model!(self, None);
        let o = popup::create(ctx, &m, &output, surface, kind, anchor, tab, (bw as f32, out_h), self.popup_gen);
        let anim = self.anim();
        ctx.animate(o.surface, anim);
        ctx.animate(surface, anim);
        self.popup = Some(o);
    }

    /// Starts the slide-out; surfaces go once it finishes.
    fn close_popup(&mut self, ctx: &mut Ctx<Self>) {
        let anim = self.anim();
        let Some(o) = self.popup.as_mut() else { return };
        if o.closing.is_some() {
            return;
        }
        o.closing = Some(o.slide(anim));
        o.started = Instant::now();
        ctx.animate(o.surface, anim);
        ctx.animate(o.bar, anim);
        ctx.destroy(o.shield);
        let serial = o.serial;
        let _ = ctx.loop_handle().insert_source(Timer::from_duration(anim), move |_, _, shell| {
            if shell.app.popup.as_ref().is_some_and(|o| o.serial == serial) {
                shell.app.destroy_popup(&mut shell.ctx);
            }
            TimeoutAction::Drop
        });
    }

    fn destroy_popup(&mut self, ctx: &mut Ctx<Self>) {
        if let Some(o) = self.popup.take() {
            ctx.destroy(o.surface);
            ctx.destroy(o.shield);
            ctx.redraw(o.bar);
            // History and entry names don't linger in memory.
            self.clip = Vec::new();
            self.pass_entries = Vec::new();
            if let Some(s) = &self._services {
                match &o.kind {
                    Kind::Network => s.network_watch(false),
                    // No-op if already answered.
                    Kind::Secret(r) => {
                        s.secret_answer(r.id, None);
                        // Next prompt once this call stack is done.
                        let _ = ctx.loop_handle().insert_source(Timer::immediate(), |_, _, shell| {
                            shell.app.next_secret(&mut shell.ctx);
                            TimeoutAction::Drop
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    fn on_notify(&mut self, ctx: &mut Ctx<Self>, mut n: services::notify::Notif) {
        use services::notify::Urgency;
        // Muted apps are dropped outright, critical or not: no popup, no history.
        if crate::notifications::is_muted(&n, &self.cfg.notifications.muted) {
            return;
        }
        match n.image.take().and_then(|i| crate::notifications::pixmap(&i)) {
            Some(pm) => {
                self.notif_images.insert(n.id, pm);
            }
            None => {
                self.notif_images.remove(&n.id);
            }
        }
        self.history.retain(|h| h.id != n.id);
        let critical = n.urgency == Urgency::Critical;
        let timeout = match n.timeout_ms {
            0 => None,
            _ if critical && n.timeout_ms < 0 => None,
            t if t < 0 => Some(Duration::from_millis(self.cfg.notifications.default_timeout_ms)),
            t => Some(Duration::from_millis(t as u64)),
        };
        let id = n.id;
        self.history.push(n);
        let max = self.cfg.notifications.history.max(1);
        while self.history.len() > max {
            let old = self.history.remove(0);
            self.notif_images.remove(&old.id);
        }
        if !self.cfg.notifications.dnd || critical {
            self.stack_show(ctx, id, timeout);
        }
        self.history_changed(ctx);
    }

    /// Shell-originated notification; `app` (a `notifications::APP_*`) is what muting matches.
    fn notify_internal(&mut self, ctx: &mut Ctx<Self>, app: &str, summary: &str, body: &str, critical: bool) {
        use services::notify::{Notif, Urgency};
        self.internal_next = self.internal_next.wrapping_add(1).max(crate::notifications::INTERNAL_BASE);
        let n = Notif {
            id: self.internal_next,
            app_name: app.into(),
            icon: String::new(),
            summary: summary.into(),
            body: body.into(),
            actions: Vec::new(),
            urgency: if critical { Urgency::Critical } else { Urgency::Normal },
            image: None,
            desktop_entry: String::new(),
            timeout_ms: -1,
            transient: false,
            resident: false,
            time: chrono::Local::now().timestamp(),
        };
        self.on_notify(ctx, n);
    }

    fn check_battery(&mut self, ctx: &mut Ctx<Self>) {
        use services::power::ChargeState;
        let Some(b) = self.power.laptop.as_ref() else { return };
        let (warn, crit, notify) = (self.cfg.battery.warn, self.cfg.battery.crit, self.cfg.battery.notify);
        let discharging = self.power.on_battery && !matches!(b.state, ChargeState::Charging | ChargeState::Full);
        let level = match b.percentage {
            p if discharging && p <= crit => 2,
            p if discharging && p <= warn => 1,
            _ => 0,
        };
        let pct = b.percentage;
        if level > self.battery_alert && notify {
            let critical = level == 2;
            let summary = if critical { "Battery critically low" } else { "Battery low" };
            self.notify_internal(ctx, crate::notifications::APP_BATTERY, summary, &format!("{pct:.0}% remaining — plug in the charger."), critical);
        }
        // Re-arm once charging or well above the warning level.
        if level == 0 && (!discharging || pct > warn + 2.0) {
            self.battery_alert = 0;
        } else {
            self.battery_alert = self.battery_alert.max(level);
        }
    }

    fn check_temperature(&mut self, ctx: &mut Ctx<Self>) {
        let Some(t) = self.sys.temp else { return };
        let c = &self.cfg.temperature;
        if !self.temp_alert && t >= c.crit {
            self.temp_alert = true;
            self.notify_internal(ctx, crate::notifications::APP_TEMPERATURE, "High temperature", &format!("CPU at {t:.0}°C."), true);
        } else if self.temp_alert && t < c.warn {
            self.temp_alert = false;
        }
    }

    /// After the loop ends: flush state that is saved lazily.
    pub fn shutdown(&mut self) {
        if self.history_save_pending {
            let keep: Vec<_> = self.history.iter().filter(|n| !n.transient).cloned().collect();
            crate::notifications::save_history(&keep);
        }
        log::info!("bye");
    }

    fn history_changed(&mut self, ctx: &mut Ctx<Self>) {
        self.redraw_bars(ctx);
        if self.popup.as_ref().is_some_and(|o| o.kind == Kind::Notifications) {
            self.refresh_popup(ctx);
        }
        if self.history_save_pending {
            return;
        }
        self.history_save_pending = true;
        let _ = ctx.loop_handle().insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, shell| {
            shell.app.history_save_pending = false;
            let keep: Vec<_> = shell.app.history.iter().filter(|n| !n.transient).cloned().collect();
            crate::notifications::save_history(&keep);
            TimeoutAction::Drop
        });
    }

    fn stack_show(&mut self, ctx: &mut Ctx<Self>, id: u32, timeout: Option<Duration>) {
        self.notif_serial += 1;
        let serial = self.notif_serial;
        if self.stack.is_none() {
            let Some(out) = self.focused_output().cloned() else { return };
            let surface = ctx.create_layer(&out, &crate::notifications::spec(&self.cfg, 1.0));
            self.stack = Some(crate::notifications::Stack { surface, output: out.name.clone(), popups: Vec::new(), ops: Vec::new(), hits: Vec::new(), h: 1.0, pointer: None });
        }
        let Some(st) = self.stack.as_mut() else { return };
        st.popups.retain(|p| p.id != id);
        st.popups.insert(0, crate::notifications::Popup { id, serial, hovered: false });
        st.popups.truncate(self.cfg.notifications.max_visible.max(1));
        self.stack_refresh(ctx);
        if let Some(d) = timeout {
            self.arm_expiry(ctx, id, serial, d);
        }
    }

    /// Hides popup `id` after `d` unless it was replaced; hovering postpones it.
    fn arm_expiry(&mut self, ctx: &mut Ctx<Self>, id: u32, serial: u64, d: Duration) {
        let _ = ctx.loop_handle().insert_source(Timer::from_duration(d), move |_, _, shell| {
            let app = &mut shell.app;
            let Some(p) = app.stack.as_ref().and_then(|s| s.popups.iter().find(|p| p.id == id && p.serial == serial)) else {
                return TimeoutAction::Drop;
            };
            if p.hovered {
                return TimeoutAction::ToDuration(Duration::from_secs(1));
            }
            if let Some(s) = app.stack.as_mut() {
                s.popups.retain(|p| p.id != id);
            }
            if app.history.iter().any(|n| n.id == id && n.transient) {
                app.notif_remove(&mut shell.ctx, id, Some(services::notify::CloseReason::Expired));
            } else {
                app.stack_refresh(&mut shell.ctx);
            }
            TimeoutAction::Drop
        });
    }

    fn stack_refresh(&mut self, ctx: &mut Ctx<Self>) {
        let m = model!(self, None);
        let Some(st) = self.stack.as_mut() else { return };
        st.popups.retain(|p| self.history.iter().any(|n| n.id == p.id));
        if st.popups.is_empty() {
            ctx.destroy(st.surface);
            self.stack = None;
            return;
        }
        let old = st.h;
        let h = crate::notifications::rebuild(st, &m, &self.history, &self.notif_images, &mut ctx.text);
        if (h - old).abs() >= 0.5 {
            ctx.set_size(st.surface, self.cfg.notifications.width.max(200), h.round() as u32);
        }
        ctx.redraw(st.surface);
    }

    /// Drops a notification everywhere; `reason` = tell the sender (closed by us).
    fn notif_remove(&mut self, ctx: &mut Ctx<Self>, id: u32, reason: Option<services::notify::CloseReason>) {
        let had = self.history.iter().any(|n| n.id == id);
        self.history.retain(|n| n.id != id);
        self.notif_images.remove(&id);
        if let (Some(r), Some(s)) = (reason, &self._services)
            && id < crate::notifications::INTERNAL_BASE
        {
            s.notify_closed(id, r);
        }
        self.stack_refresh(ctx);
        if had {
            self.history_changed(ctx);
        }
    }

    fn notif_clear(&mut self, ctx: &mut Ctx<Self>) {
        let ids: Vec<u32> = self.history.iter().map(|n| n.id).collect();
        for id in ids {
            self.notif_remove(ctx, id, Some(services::notify::CloseReason::Dismissed));
        }
    }

    /// Runs action `key` (if the sender offered it), then dismisses unless resident.
    fn notif_invoke(&mut self, ctx: &mut Ctx<Self>, id: u32, key: &str) {
        let Some(n) = self.history.iter().find(|n| n.id == id) else { return };
        let offered = n.actions.iter().any(|(k, _)| k == key);
        let resident = n.resident;
        if offered {
            if let Some(s) = &self._services
                && id < crate::notifications::INTERNAL_BASE
            {
                s.notify_action(id, key);
            }
            if !resident {
                self.notif_remove(ctx, id, Some(services::notify::CloseReason::Dismissed));
            }
            if self.popup.as_ref().is_some_and(|o| o.kind == Kind::Notifications) {
                self.close_popup(ctx);
            }
        } else if let Some(s) = self.stack.as_mut() {
            // No default action: clicking just hides the popup (it stays in the center).
            s.popups.retain(|p| p.id != id);
            self.stack_refresh(ctx);
        }
    }

    /// Adds `app` to `notifications.muted` and hides its open popups.
    fn notif_mute(&mut self, ctx: &mut Ctx<Self>, app: &str) {
        if self.cfg.notifications.muted.iter().any(|m| m == app) {
            return;
        }
        let mut muted = self.cfg.notifications.muted.clone();
        muted.push(app.to_owned());
        if let Err(e) = config::edit::set_list(&config::config_path(), &["notifications", "muted"], &muted) {
            log::warn!("mute: {e}");
            return;
        }
        self.cfg.notifications.muted = muted;
        let from_app: Vec<u32> = self.history.iter().filter(|n| crate::notifications::mute_key(n) == Some(app)).map(|n| n.id).collect();
        self.history.retain(|n| !from_app.contains(&n.id));
        for id in &from_app {
            self.notif_images.remove(id);
        }
        if let Some(s) = self.stack.as_mut() {
            s.popups.retain(|p| !from_app.contains(&p.id));
        }
        self.stack_refresh(ctx);
        self.history_changed(ctx);
    }

    fn set_dnd(&mut self, ctx: &mut Ctx<Self>, on: bool) {
        self.cfg.notifications.dnd = on;
        if let Err(e) = config::edit::set(&config::config_path(), &["notifications", "dnd"], on) {
            log::warn!("dnd: {e}");
        }
        self.redraw_bars(ctx);
        self.refresh_popup(ctx);
    }

    fn stack_pointer(&mut self, ctx: &mut Ctx<Self>, ev: PointerEvent) {
        let Some(st) = self.stack.as_mut() else { return };
        match ev.kind {
            PointerKind::Enter | PointerKind::Motion => st.pointer = Some(ev.pos),
            PointerKind::Leave => st.pointer = None,
            PointerKind::Press(ui::button::LEFT) => {
                if let Some(a) = crate::notifications::hit_at(st, ev.pos).map(|h| h.action.clone()) {
                    self.popup_action(ctx, a, None);
                }
                return;
            }
            PointerKind::Press(ui::button::RIGHT) => {
                if let Some(id) = crate::notifications::card_at(st, ev.pos) {
                    st.popups.retain(|p| p.id != id);
                    self.stack_refresh(ctx);
                }
                return;
            }
            _ => return,
        }
        let hovered = st.pointer.and_then(|p| crate::notifications::card_at(st, p));
        for p in &mut st.popups {
            p.hovered = Some(p.id) == hovered;
        }
        self.stack_refresh(ctx);
    }

    fn track_mru(&mut self) {
        if self.switcher.is_some() {
            return;
        }
        if let Some(id) = self.view.monitors.iter().find(|m| m.focused).map(|m| m.active_workspace.id).filter(|id| *id > 0)
            && self.mru.first() != Some(&id)
        {
            self.mru.retain(|x| *x != id);
            self.mru.insert(0, id);
            self.mru.truncate(64);
        }
    }

    fn redraw_views(&self, ctx: &mut Ctx<Self>) {
        if let Some(o) = &self.overview {
            for (s, _) in &o.surfaces {
                ctx.redraw(*s);
            }
        }
        if let Some(s) = &self.switcher {
            ctx.redraw(s.surface);
        }
    }

    /// Captures thumbnails of the windows on `ws` (all regular workspaces if `None`).
    fn request_thumbs(&mut self, ctx: &mut Ctx<Self>, ws: Option<&[i64]>) {
        let addrs: Vec<String> = self
            .view
            .clients
            .iter()
            .filter(|c| c.mapped && c.workspace.id > 0 && ws.is_none_or(|w| w.contains(&c.workspace.id)))
            .map(|c| c.address.clone())
            .collect();
        for a in addrs {
            if !self.thumb_reqs.values().any(|x| *x == a) && !self.thumb_queue.contains(&a) {
                self.thumb_queue.push_back(a);
            }
        }
        self.pump_thumbs(ctx);
    }

    /// At most two captures in flight: each holds a full-size frame.
    fn pump_thumbs(&mut self, ctx: &mut Ctx<Self>) {
        while self.thumb_reqs.len() < 2 {
            let Some(a) = self.thumb_queue.pop_front() else { break };
            if let Some(token) = ctx.capture_window(&a, false) {
                self.thumb_reqs.insert(token, a);
            }
        }
    }

    fn wallpaper(&mut self) -> Option<std::rc::Rc<ui::Pixmap>> {
        if self.wallpaper.is_none() {
            self.wallpaper = Some(crate::overview::load_wallpaper(&self.cfg.overview.wallpaper));
        }
        self.wallpaper.clone().flatten()
    }

    fn overview_toggle(&mut self, ctx: &mut Ctx<Self>) {
        if let Some(o) = self.overview.take() {
            for (s, _) in o.surfaces {
                ctx.destroy(s);
            }
            trim_heap();
            return;
        }
        self.close_switcher(ctx);
        self.close_popup(ctx);
        self.wallpaper();
        let focused = self.focused_output().map(|o| o.name.clone());
        let outs = self.outputs.clone();
        let surfaces = outs
            .iter()
            .filter(|o| self.view.monitors.iter().any(|m| m.name == o.name))
            .map(|o| (ctx.create_layer(o, &crate::overview::spec(Some(&o.name) == focused.as_ref())), o.name.clone()))
            .collect();
        self.overview = Some(crate::overview::Overview { surfaces, pointer: None });
        self.request_thumbs(ctx, None);
    }

    fn overview_click(&mut self, ctx: &mut Ctx<Self>, surface: SurfaceId, pos: ui::Point) {
        use crate::overview::{Hit, hit, layout};
        let Some(o) = &self.overview else { return };
        let Some((_, out)) = o.surfaces.iter().find(|(s, _)| *s == surface) else { return };
        let Some(mon) = self.view.monitors.iter().find(|m| &m.name == out) else { return };
        let Some(((w, h), _)) = ctx.geometry(surface) else { return };
        let tiles = layout(&self.view, mon, &self.cfg, w as f32, h as f32);
        let res = match hit(&self.view, mon, &tiles, pos) {
            Hit::Window(a) => self.hypr.dispatch(&format!("hl.dsp.focus({{ window = {} }})", hypr::lua_str(&format!("address:{a}")))),
            Hit::Workspace(id) => self.hypr.dispatch(&format!("hl.dsp.focus({{ workspace = {id} }})")),
            Hit::Close => Ok(()),
        };
        if let Err(e) = res {
            log::warn!("overview: {e}");
        }
        self.overview_toggle(ctx);
    }

    /// Opens the switcher (moving to the next workspace) or steps it.
    fn switcher_step(&mut self, ctx: &mut Ctx<Self>, d: i32, hold: bool) {
        let dur = Duration::from_millis(self.cfg.switcher.anim_ms);
        if let Some(s) = self.switcher.as_mut() {
            s.step(d, dur);
            ctx.animate(s.surface, dur);
            self.arm_switcher_timeout(ctx);
            return;
        }
        let Some(mon) = self.view.monitors.iter().find(|m| m.focused).cloned() else { return };
        let items = crate::switcher::items(&self.view, &mon, &self.mru, self.cfg.switcher.mru);
        if items.len() < 2 {
            return;
        }
        let Some(out) = self.outputs.iter().find(|o| o.name == mon.name).cloned() else { return };
        self.close_popup(ctx);
        self.wallpaper();
        let cur = items.iter().position(|w| *w == mon.active_workspace.id).unwrap_or(0);
        let (_, ch) = crate::switcher::card(&self.cfg.switcher, &mon);
        let surface = ctx.create_layer(&out, &crate::switcher::spec(ch));
        self.request_thumbs(ctx, Some(&items));
        let mut s = crate::switcher::Switcher { surface, output: out.name.clone(), items, sel: cur, from: cur as f32, moved: Instant::now(), serial: 0, hold };
        s.step(d, dur);
        ctx.animate(surface, dur);
        self.switcher = Some(s);
        self.arm_switcher_timeout(ctx);
    }

    /// Switches anyway after `timeout_s` without input (Alt release missed).
    fn arm_switcher_timeout(&mut self, ctx: &mut Ctx<Self>) {
        self.switch_serial += 1;
        let serial = self.switch_serial;
        let Some(s) = self.switcher.as_mut() else { return };
        s.serial = serial;
        let t = Duration::from_secs(self.cfg.switcher.timeout_s.max(1));
        let _ = ctx.loop_handle().insert_source(Timer::from_duration(t), move |_, _, shell| {
            match shell.app.switcher.as_ref() {
                Some(s) if s.serial == serial && s.hold => shell.app.switcher_confirm(&mut shell.ctx),
                Some(s) if s.serial == serial => shell.app.close_switcher(&mut shell.ctx),
                _ => {}
            }
            TimeoutAction::Drop
        });
    }

    fn switcher_confirm(&mut self, ctx: &mut Ctx<Self>) {
        let Some(s) = self.switcher.take() else { return };
        ctx.destroy(s.surface);
        trim_heap();
        if let Some(ws) = s.items.get(s.sel)
            && let Err(e) = self.hypr.dispatch(&format!("hl.dsp.focus({{ workspace = {ws} }})"))
        {
            log::warn!("switcher: {e}");
        }
    }

    fn close_switcher(&mut self, ctx: &mut Ctx<Self>) {
        if let Some(s) = self.switcher.take() {
            ctx.destroy(s.surface);
            trim_heap();
        }
    }

    fn focused_output(&self) -> Option<&OutputRef> {
        let name = self.view.monitors.iter().find(|m| m.focused).map(|m| m.name.as_str());
        self.outputs.iter().find(|o| Some(o.name.as_str()) == name).or(self.outputs.first())
    }

    fn osd_audio(&mut self, ctx: &mut Ctx<Self>, kind: crate::osd::Kind) {
        let node = if kind == crate::osd::Kind::Mic { self.audio.source() } else { self.audio.sink() };
        let Some(n) = node else { return };
        let mic_muted = self.audio.source().is_none_or(|s| s.mute || s.volume <= 0.0);
        let shown = crate::osd::Shown { kind, value: n.volume, muted: n.mute, mic_muted: kind == crate::osd::Kind::Volume && mic_muted };
        self.show_osd(ctx, shown);
    }

    /// Shows (or updates) the OSD on the focused output and restarts its timeout.
    fn show_osd(&mut self, ctx: &mut Ctx<Self>, shown: crate::osd::Shown) {
        if !self.cfg.osd.kinds.iter().any(|k| k == shown.kind.key()) {
            return;
        }
        let Some(out) = self.focused_output().cloned() else { return };
        self.osd_serial += 1;
        let serial = self.osd_serial;
        match self.osd.as_mut().filter(|o| o.output == out.name) {
            Some(o) => {
                o.shown = shown;
                o.serial = serial;
                ctx.redraw(o.surface);
            }
            None => {
                if let Some(o) = self.osd.take() {
                    ctx.destroy(o.surface);
                }
                let out_h = self.view.monitors.iter().find(|m| m.name == out.name).map(|m| m.height as f32 / m.scale as f32).unwrap_or(1080.0);
                let surface = ctx.create_layer(&out, &crate::osd::spec(out_h, self.cfg.osd.offset));
                ctx.set_click_through(surface);
                self.osd = Some(crate::osd::Osd { shown, surface, output: out.name.clone(), serial });
            }
        }
        let timeout = Duration::from_millis(self.cfg.osd.timeout_ms.max(200));
        let _ = ctx.loop_handle().insert_source(Timer::from_duration(timeout), move |_, _, shell| {
            if shell.app.osd.as_ref().is_some_and(|o| o.serial == serial)
                && let Some(o) = shell.app.osd.take()
            {
                shell.ctx.destroy(o.surface);
            }
            TimeoutAction::Drop
        });
    }

    /// `up`/`down` step by 5 %, a number sets a percentage. Applied via logind.
    fn brightness(&mut self, ctx: &mut Ctx<Self>, arg: &str) -> String {
        use services::brightness as bl;
        let Some(b) = bl::read() else { return "error: no backlight".into() };
        let value = match arg {
            "up" => bl::step(&b, 5),
            "down" => bl::step(&b, -5),
            n => match n.trim_end_matches('%').parse::<u32>() {
                Ok(p) => ((b.max as u64 * p.min(100) as u64) / 100).max(1) as u32,
                Err(_) => return "error: usage: brightness up|down|<percent>".into(),
            },
        };
        if let Some(s) = &self._services {
            let b2 = bl::Backlight { name: b.name.clone(), cur: b.cur, max: b.max };
            s.runtime().spawn(async move {
                if let Err(e) = bl::set(&b2, value).await {
                    log::warn!("brightness: {e}");
                }
            });
        }
        let frac = if b.max > 0 { value as f32 / b.max as f32 } else { 0.0 };
        self.show_osd(ctx, crate::osd::Shown { kind: crate::osd::Kind::Brightness, value: frac, muted: false, mic_muted: false });
        "ok".into()
    }

    /// Opens a picker on the focused output, or closes it if it is already open.
    fn toggle_picker(&mut self, ctx: &mut Ctx<Self>, kind: Kind) -> String {
        if self.popup.as_ref().is_some_and(|o| o.kind == kind && o.closing.is_none()) {
            self.close_popup(ctx);
            return "ok".into();
        }
        let focused = self.view.monitors.iter().find(|m| m.focused).map(|m| m.name.clone());
        let Some(bi) = self.bars.iter().position(|b| Some(&b.output.name) == focused.as_ref()).or((!self.bars.is_empty()).then_some(0)) else {
            return "error: no bar".into();
        };
        self.open_popup(ctx, bi, kind, Rect::new(0.0, 0.0, 1.0, 1.0));
        "ok".into()
    }

    /// Shows the oldest queued secret prompt unless one is already up.
    fn next_secret(&mut self, ctx: &mut Ctx<Self>) {
        if self.popup.as_ref().is_some_and(|o| matches!(o.kind, Kind::Secret(_))) || self.bars.is_empty() {
            return;
        }
        let Some(r) = self.secrets.pop_front() else { return };
        let focused = self.view.monitors.iter().find(|m| m.focused).map(|m| m.name.clone());
        let bi = self.bars.iter().position(|b| Some(&b.output.name) == focused.as_ref()).unwrap_or(0);
        self.open_popup(ctx, bi, Kind::Secret(r), Rect::new(0.0, 0.0, 1.0, 1.0));
    }

    /// The inhibitor lives on the first bar; re-applied when bars change.
    fn set_idle(&mut self, ctx: &mut Ctx<Self>, on: bool) {
        self.idle = on;
        for (i, b) in self.bars.iter().enumerate() {
            if !ctx.set_idle_inhibit(b.surface, on && i == 0) && on {
                log::warn!("idle inhibit unavailable");
                break;
            }
        }
        self.redraw_bars(ctx);
        self.refresh_popup(ctx);
    }

    /// Rebuilds the open popup's content (state changed) and resizes it if needed.
    fn refresh_popup(&mut self, ctx: &mut Ctx<Self>) {
        let m = model!(self, None);
        let Some(o) = self.popup.as_mut() else { return };
        let w = popup::width(&o.kind, &o.st, &self.cfg);
        let width_changed = (w - o.w).abs() >= 1.0;
        o.w = w;
        let ch = popup::rebuild(o, &m, &mut ctx.text);
        if o.closing.is_none() {
            let h = ch.min(o.max_h).round();
            if width_changed || (h - o.h).abs() >= 1.0 {
                o.h = h;
                ctx.set_size(o.surface, o.w.round() as u32, o.surf_h().round() as u32);
                // The bar paints the popup's background behind its items.
                ctx.redraw(o.bar);
                if width_changed && !popup::is_dialog(&o.kind) {
                    o.x = popup::place_x(o.anchor, o.w, o.out_w, o.tab.as_ref().map(|_| self.cfg.theme.radius));
                    ctx.set_margin(o.surface, (0, 0, 0, o.x.round() as i32));
                }
            }
            o.scroll = o.scroll.min(o.max_scroll());
        }
        ctx.redraw(o.surface);
    }

    fn popup_pointer(&mut self, ctx: &mut Ctx<Self>, ev: PointerEvent) {
        let Some(o) = self.popup.as_mut() else { return };
        if ev.surface == o.shield {
            if matches!(ev.kind, PointerKind::Press(_)) {
                self.close_popup(ctx);
            }
            return;
        }
        match ev.kind {
            PointerKind::Enter | PointerKind::Motion => o.pointer = Some(ev.pos),
            PointerKind::Leave => o.pointer = None,
            PointerKind::Scroll { dy, .. } => {
                o.scroll = (o.scroll + dy as f32 * 40.0).clamp(0.0, o.max_scroll());
            }
            PointerKind::Press(button) => {
                // Clicking the tab pushes the folder back in.
                if o.on_tab(ev.pos) {
                    self.close_popup(ctx);
                    return;
                }
                let Some(hit) = o.hit_at(ev.pos).cloned() else { return };
                let frac = hit.slider.then(|| ((ev.pos.x - hit.rect.x) / hit.rect.w).clamp(0.0, 1.0));
                let action = match button {
                    ui::button::LEFT => Some(hit.action),
                    ui::button::RIGHT => hit.right,
                    _ => None,
                };
                if let Some(a) = action {
                    self.popup_action(ctx, a, frac);
                }
                return;
            }
            PointerKind::Release(_) => return,
        }
        self.refresh_popup(ctx);
    }

    /// Writes a settings value and applies it at once (the file watcher would, a bit later).
    fn pref_write(&mut self, ctx: &mut Ctx<Self>, key: &'static str, val: config::edit::Val) -> bool {
        let keys: Vec<&str> = key.split('.').collect();
        // Picking a theme drops the colour overrides, or it would seem to do nothing.
        let clear = if key == "theme.name" { config::theme::COLOR_KEYS } else { &[] };
        let res = config::edit::set_and_clear(&config::config_path(), &keys, val, clear);
        let ok = res.is_ok();
        if let Some(o) = self.popup.as_mut() {
            o.st.error = res.err().map(|e| e.to_string());
        }
        if ok {
            self.reload(ctx);
        }
        self.refresh_popup(ctx);
        ok
    }

    /// `msg theme <name>`: writes `theme.name` (dropping colour overrides) and applies it.
    fn set_theme(&mut self, ctx: &mut Ctx<Self>, name: &str) -> String {
        if let Err(e) = config::theme::resolve(name) {
            return format!("error: {e}");
        }
        let res = config::edit::set_and_clear(&config::config_path(), &["theme", "name"], name, config::theme::COLOR_KEYS);
        match res {
            Ok(()) => {
                self.reload(ctx);
                "ok".into()
            }
            Err(e) => format!("error: {e}"),
        }
    }

    /// Saves the settings field being edited; false (and still editing) if invalid.
    fn pref_commit(&mut self, ctx: &mut Ctx<Self>) -> bool {
        let Some(o) = self.popup.as_mut() else { return true };
        let Some(key) = o.st.editing.take() else { return true };
        let Some(fd) = popup::prefs::field(key) else { return true };
        let input = std::mem::take(&mut o.st.input);
        match popup::prefs::parse_input(fd.kind, &input) {
            Ok(v) if config::edit::get(&self.cfg, key).as_ref() == Some(&v) => {
                self.refresh_popup(ctx);
                true
            }
            Ok(v) => {
                let ok = self.pref_write(ctx, key, v);
                if !ok && let Some(o) = self.popup.as_mut() {
                    o.st.editing = Some(key);
                    o.st.input = input;
                    self.refresh_popup(ctx);
                }
                ok
            }
            Err(e) => {
                o.st.editing = Some(key);
                o.st.input = input;
                o.st.error = Some(e);
                self.refresh_popup(ctx);
                false
            }
        }
    }

    fn popup_key(&mut self, ctx: &mut Ctx<Self>, ev: KeyEvent) {
        let Some(o) = self.popup.as_mut() else { return };
        if !ev.pressed || o.closing.is_some() {
            return;
        }
        if o.st.editing.is_some() {
            match ev.keysym {
                Keysym::Escape => {
                    o.st.editing = None;
                    o.st.input.clear();
                    o.st.error = None;
                }
                Keysym::Return | Keysym::KP_Enter => {
                    self.pref_commit(ctx);
                    return;
                }
                Keysym::Tab | Keysym::ISO_Left_Tab => {
                    if !self.pref_commit(ctx) {
                        return;
                    }
                    let Some(o) = self.popup.as_mut() else { return };
                    o.st.editing = None;
                    return self.popup_key(ctx, ev);
                }
                Keysym::BackSpace => {
                    o.st.input.pop();
                }
                _ => match ev.utf8.filter(|t| !t.chars().any(char::is_control)) {
                    Some(t) => o.st.input.push_str(&t),
                    None => return,
                },
            }
            return self.refresh_popup(ctx);
        }
        let picker = popup::is_picker(&o.kind);
        let editing = picker || matches!(o.kind, Kind::LabelEdit { .. } | Kind::Secret(_));
        let secret = matches!(o.kind, Kind::Secret(_));
        let focus = o.focusables();
        let step = |o: &mut popup::Open, d: i32| {
            if focus.is_empty() {
                return;
            }
            let n = focus.len() as i32;
            let cur = o.sel.map_or(if d > 0 { -1 } else { n }, |s| s as i32);
            let next = (cur + d).rem_euclid(n) as usize;
            o.sel = Some(next);
            // Keep the selection visible.
            let r = o.hits[focus[next]].rect;
            if r.y < o.scroll {
                o.scroll = r.y.max(0.0);
            } else if r.bottom() > o.scroll + o.h {
                o.scroll = (r.bottom() - o.h + 8.0).min(o.max_scroll());
            }
        };
        match ev.keysym {
            Keysym::Escape => return self.close_popup(ctx),
            Keysym::Down => step(o, 1),
            Keysym::Up => step(o, -1),
            Keysym::Tab => step(o, if ev.mods.shift { -1 } else { 1 }),
            Keysym::ISO_Left_Tab => step(o, -1),
            Keysym::Return | Keysym::KP_Enter => {
                let action = if picker {
                    o.sel.and_then(|s| focus.get(s)).or(focus.first()).map(|&i| o.hits[i].action.clone())
                } else if secret {
                    Some(PAction::SecretSubmit)
                } else if editing {
                    Some(PAction::LabelSave)
                } else {
                    o.sel.and_then(|s| focus.get(s)).map(|&i| o.hits[i].action.clone())
                };
                if let Some(a) = action {
                    self.popup_action(ctx, a, None);
                }
                return;
            }
            Keysym::BackSpace if editing => {
                if secret {
                    o.st.secret.pop();
                } else {
                    o.st.input.pop();
                }
                if picker {
                    o.sel = Some(0);
                    o.scroll = 0.0;
                }
            }
            _ if editing => {
                if let Some(t) = ev.utf8.filter(|t| !t.chars().any(char::is_control)) {
                    if secret {
                        o.st.secret.push_str(&t);
                    } else {
                        o.st.input.push_str(&t);
                    }
                    if picker {
                        o.sel = Some(0);
                        o.scroll = 0.0;
                    }
                }
            }
            _ => return,
        }
        self.refresh_popup(ctx);
    }

    fn popup_action(&mut self, ctx: &mut Ctx<Self>, action: PAction, frac: Option<f32>) {
        // Clicking away from a settings field saves it; a stepper on that field replaces it.
        if let Some(key) = self.popup.as_ref().and_then(|o| o.st.editing) {
            match &action {
                PAction::PrefEdit(k) if *k == key => return,
                PAction::PrefSet(k, _) if *k == key => {
                    if let Some(o) = self.popup.as_mut() {
                        o.st.editing = None;
                        o.st.input.clear();
                    }
                }
                _ => {
                    if !self.pref_commit(ctx) {
                        return;
                    }
                }
            }
        }
        let svc = self._services.as_ref();
        let res = match &action {
            PAction::None => Ok(()),
            PAction::Close => {
                self.close_popup(ctx);
                Ok(())
            }
            PAction::Open(kind) => {
                let Some(o) = &self.popup else { return };
                let (bar, anchor) = (o.bar, o.anchor);
                if let Some(i) = self.bars.iter().position(|b| b.surface == bar) {
                    self.open_popup(ctx, i, kind.clone(), anchor);
                }
                Ok(())
            }
            PAction::Dispatch(expr) => {
                self.close_popup(ctx);
                self.hypr.dispatch(expr)
            }
            PAction::Exec(cmd) => {
                self.close_popup(ctx);
                self.hypr.exec(cmd)
            }
            PAction::Volume { id } => {
                let max = self.cfg.volume.max.max(100) as f32 / 100.0;
                if let (Some(s), Some(f)) = (svc, frac) {
                    s.audio(AudioCmd::SetVolume { id: *id, volume: f * max });
                }
                Ok(())
            }
            PAction::Mute { id } => {
                if let Some(s) = svc {
                    s.audio(AudioCmd::ToggleMute { id: *id });
                }
                Ok(())
            }
            PAction::DefaultNode { id } => {
                if let Some(s) = svc {
                    s.audio(AudioCmd::SetDefault { id: *id });
                }
                Ok(())
            }
            PAction::TrayItem { address, menu_path, id } => {
                if let Some(s) = svc {
                    s.tray(TrayCmd::MenuItem { address: address.clone(), menu_path: menu_path.clone(), id: *id });
                }
                self.close_popup(ctx);
                Ok(())
            }
            PAction::Month(d) => {
                if let Some(o) = self.popup.as_mut() {
                    o.st.month = if *d == 0 { 0 } else { o.st.month + d };
                }
                self.refresh_popup(ctx);
                Ok(())
            }
            PAction::MoveWindow { address, workspace } => {
                self.close_popup(ctx);
                self.hypr.dispatch(&format!(
                    "hl.dsp.window.move({{ workspace = {workspace}, window = {} }})",
                    hypr::lua_str(&format!("address:{address}"))
                ))
            }
            PAction::CloseWindow(address) => {
                self.close_popup(ctx);
                self.hypr.dispatch(&format!("hl.dsp.window.close({{ window = {} }})", hypr::lua_str(&format!("address:{address}"))))
            }
            PAction::LabelSave => {
                if let Some(popup::Open { kind: Kind::LabelEdit { class }, st, .. }) = &self.popup {
                    self.labels.set(class, st.input.trim());
                    self.redraw_bars(ctx);
                }
                self.close_popup(ctx);
                Ok(())
            }
            PAction::Confirmed(c) => {
                self.close_popup(ctx);
                match c {
                    Confirm::Logout => self.hypr.dispatch("hl.dsp.exit()"),
                    Confirm::Reboot => self.hypr.exec("systemctl reboot"),
                    Confirm::Poweroff => self.hypr.exec("systemctl poweroff"),
                }
            }
            PAction::Eval(lua) => {
                self.close_popup(ctx);
                self.hypr.eval(lua)
            }
            PAction::Category(c) => {
                if let Some(o) = self.popup.as_mut() {
                    o.st.category = Some(c.clone());
                    o.scroll = 0.0;
                }
                self.refresh_popup(ctx);
                Ok(())
            }
            PAction::Launch(id) | PAction::LaunchAction { id, .. } => {
                self.close_popup(ctx);
                let idx = if let PAction::LaunchAction { idx, .. } = &action { Some(*idx) } else { None };
                popup::picker::push_recent(&mut self.recent, id);
                match self.apps.iter().find(|a| &a.id == id) {
                    Some(a) => {
                        let exec = idx.and_then(|i| a.actions.get(i)).map_or(a.exec.as_str(), |x| x.exec.as_str());
                        if a.terminal {
                            self.hypr.exec(&format!("{} -e {}", self.cfg.general.terminal, exec))
                        } else {
                            self.hypr.exec(exec)
                        }
                    }
                    None => Ok(()),
                }
            }
            PAction::PassType(entry) | PAction::PassCopy(entry) => {
                let typing = matches!(action, PAction::PassType(_));
                self.close_popup(ctx);
                if let Some(s) = &self._services {
                    let (entry, store) = (entry.clone(), services::pass::store_dir(&self.cfg.pass.store));
                    // Wait for the dialog to go and focus to return before typing.
                    let delay = Duration::from_millis(self.cfg.pass.type_delay_ms) + self.anim();
                    s.runtime().spawn(async move {
                        let r = if typing {
                            services::pass::type_first_line(&entry, &store, delay).await
                        } else {
                            services::pass::copy_first_line(&entry, &store).await
                        };
                        if let Err(e) = r {
                            log::warn!("pass {entry}: {e}");
                        }
                    });
                }
                Ok(())
            }
            PAction::ClipCopy(line) => {
                self.close_popup(ctx);
                if let Some(s) = &self._services {
                    let line = line.clone();
                    s.runtime().spawn(async move {
                        if let Err(e) = services::clipboard::copy(&line).await {
                            log::warn!("clipboard copy: {e}");
                        }
                    });
                }
                Ok(())
            }
            PAction::ClipDelete(line) => {
                self.clip.retain(|e| &e.line != line);
                if let Some(s) = svc {
                    let line = line.clone();
                    s.runtime().spawn(async move {
                        if let Err(e) = services::clipboard::delete(&line).await {
                            log::warn!("clipboard delete: {e}");
                        }
                    });
                }
                self.refresh_popup(ctx);
                Ok(())
            }
            PAction::Rearrange(output) => {
                self.close_popup(ctx);
                self.rearrange(output)
            }
            PAction::Sensor(name) => {
                self.close_popup(ctx);
                self.sampler.sensor = Some(name.clone());
                self.sampler.slow(&mut self.sys);
                self.redraw_bars(ctx);
                config::edit::set(&config::config_path(), &["temperature", "sensor"], name.as_str()).map_err(Into::into)
            }
            PAction::Expand(key) => {
                if let Some(o) = self.popup.as_mut()
                    && !o.st.expanded.remove(key)
                {
                    o.st.expanded.insert(key.clone());
                }
                self.refresh_popup(ctx);
                Ok(())
            }
            PAction::Reconnect(name) => {
                if let Some(s) = svc {
                    s.smetrics(serde_json::json!({"cmd": "reconnect", "servers": [name]}));
                }
                Ok(())
            }
            PAction::NetToggle { uuid, up } => {
                if let Some(s) = svc {
                    let uuid = uuid.clone();
                    s.network(if *up { NetCmd::Up { uuid } } else { NetCmd::Down { uuid } });
                }
                Ok(())
            }
            PAction::Governor(g) => {
                // Only values the kernel offers; passed as argv, never through a shell.
                if let Some(s) = svc
                    && self.sys.governors.contains(g)
                {
                    s.run("pkexec", vec!["cpupower".into(), "frequency-set".into(), "-g".into(), g.clone()]);
                }
                Ok(())
            }
            PAction::SetScale { output, scale } => {
                let lua = format!("hl.monitor({{ output = {}, scale = {scale:.6} }})", hypr::lua_str(output));
                let r = self.hypr.eval(&lua);
                self.schedule_monitor_refresh(ctx);
                r
            }
            PAction::ToggleOutput { output, enable } => {
                let r = self.hypr.eval(&monitor_lua(output, !enable));
                self.schedule_monitor_refresh(ctx);
                r
            }
            PAction::Solo(output) => {
                let mut lua = monitor_lua(output, false);
                for mo in self.view.monitors.iter().filter(|mo| &mo.name != output && !mo.disabled) {
                    lua += " ";
                    lua += &monitor_lua(&mo.name, true);
                }
                let r = self.hypr.eval(&lua);
                self.schedule_monitor_refresh(ctx);
                r
            }
            PAction::Lock => {
                self.close_popup(ctx);
                self.hypr.exec(&self.cfg.power.lock)
            }
            PAction::Wifi(on) => {
                if let Some(s) = svc {
                    s.network(NetCmd::Wifi(*on));
                }
                Ok(())
            }
            PAction::Scan => {
                if let Some(s) = svc {
                    s.network(NetCmd::Scan);
                }
                Ok(())
            }
            PAction::Join { ssid, ap } => {
                if let Some(s) = svc {
                    s.network(NetCmd::Join { ssid: ssid.clone(), ap: ap.clone() });
                }
                Ok(())
            }
            PAction::Bt(cmd) => {
                if let Some(s) = svc {
                    s.bluetooth(cmd.clone());
                }
                Ok(())
            }
            PAction::Idle => {
                self.set_idle(ctx, !self.idle);
                Ok(())
            }
            PAction::Profile(name) => {
                if let Some(s) = svc
                    && self.profiles.profiles.contains(name)
                {
                    s.profile(name.clone());
                }
                Ok(())
            }
            PAction::Tlp(cmd) => {
                if let Some(s) = svc {
                    s.tlp(*cmd);
                }
                Ok(())
            }
            PAction::Reveal => {
                if let Some(o) = self.popup.as_mut()
                    && !o.st.expanded.remove("reveal")
                {
                    o.st.expanded.insert("reveal".into());
                }
                self.refresh_popup(ctx);
                Ok(())
            }
            PAction::SecretSubmit => {
                if let Some(o) = self.popup.as_mut()
                    && let Kind::Secret(r) = &o.kind
                    && !o.st.secret.is_empty()
                {
                    let secret = std::mem::take(&mut o.st.secret);
                    if let Some(s) = svc {
                        s.secret_answer(r.id, Some(secret));
                    }
                    self.close_popup(ctx);
                }
                Ok(())
            }
            PAction::NotifDefault(id) => {
                self.notif_invoke(ctx, *id, "default");
                Ok(())
            }
            PAction::NotifAction(id, key) => {
                self.notif_invoke(ctx, *id, key);
                Ok(())
            }
            PAction::NotifDismiss(id) => {
                self.notif_remove(ctx, *id, Some(services::notify::CloseReason::Dismissed));
                Ok(())
            }
            PAction::NotifClearAll => {
                self.notif_clear(ctx);
                Ok(())
            }
            PAction::NotifMute(app) => {
                self.notif_mute(ctx, app);
                Ok(())
            }
            PAction::Dnd => {
                self.set_dnd(ctx, !self.cfg.notifications.dnd);
                Ok(())
            }
            PAction::PrefTab(i) => {
                if let Some(o) = self.popup.as_mut() {
                    o.st.tab = *i;
                    o.st.error = None;
                    if *i == popup::prefs::THEMES_TAB {
                        o.st.themes = config::theme::list();
                    }
                    o.scroll = 0.0;
                }
                self.refresh_popup(ctx);
                Ok(())
            }
            PAction::PrefSet(key, v) => {
                self.pref_write(ctx, key, v.clone());
                Ok(())
            }
            PAction::PrefEdit(key) => {
                let cur = config::edit::get(&self.cfg, key);
                if let (Some(o), Some(fd)) = (self.popup.as_mut(), popup::prefs::field(key)) {
                    o.st.editing = Some(key);
                    o.st.input = popup::prefs::show(fd.kind, cur.as_ref());
                    o.st.error = None;
                }
                self.refresh_popup(ctx);
                Ok(())
            }
            PAction::ReloadConfig => {
                self.reload(ctx);
                Ok(())
            }
            PAction::ToggleItem(key) => {
                let items = toggle_item(&self.cfg.bar.items, key);
                config::edit::set_list(&config::config_path(), &["bar", "items"], &items).map_err(Into::into)
            }
            PAction::ClaudeRefresh => {
                if let Some(s) = svc {
                    s.claude_refresh(true);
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
    fn shortcut(&mut self, ctx: &mut Ctx<Self>, name: &str, pressed: bool) {
        log::debug!("shortcut shell42:{name} {}", if pressed { "pressed" } else { "released" });
        if !pressed {
            return;
        }
        let kind = match name {
            "launcher" => Kind::Launcher,
            "passmenu" => Kind::Pass,
            "clipboard" => Kind::Clipboard,
            "notifications" => {
                self.command(ctx, "notifications");
                return;
            }
            "overview" => return self.overview_toggle(ctx),
            "switcher" => return self.switcher_step(ctx, 1, true),
            _ => return,
        };
        self.toggle_picker(ctx, kind);
    }

    fn captured(&mut self, ctx: &mut Ctx<Self>, token: u64, frame: Option<ui::Pixmap>) {
        if let Some(addr) = self.thumb_reqs.remove(&token) {
            let m = crate::overview::THUMB_MAX;
            if let Some(pm) = frame.and_then(|f| ui::image::downscale(&f, m, m)) {
                self.thumbs.insert(addr, std::rc::Rc::new(pm));
                self.redraw_views(ctx);
            }
            self.pump_thumbs(ctx);
            return;
        }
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
        self.outputs.retain(|o| o.wl != output.wl);
        if self.overview.as_ref().is_some_and(|o| o.surfaces.iter().any(|(_, n)| *n == output.name)) {
            self.overview_toggle(ctx);
        }
        if self.switcher.as_ref().is_some_and(|s| s.output == output.name) {
            self.close_switcher(ctx);
        }
        self.outputs.push(output.clone());
        if !self.cfg.bar.on_output(&output.name) {
            return;
        }
        let surface = ctx.create_layer(output, &bar::layer_spec(&self.cfg));
        self.bars.push(BarState::new(surface, output.clone()));
        if self.idle {
            self.set_idle(ctx, true);
        }
    }

    fn output_removed(&mut self, ctx: &mut Ctx<Self>, output: &OutputRef) {
        if self.popup.as_ref().is_some_and(|o| o.output == output.name) {
            self.destroy_popup(ctx);
        }
        self.bars.retain(|b| b.output.wl != output.wl);
        self.outputs.retain(|o| o.wl != output.wl);
        if self.stack.as_ref().is_some_and(|s| s.output == output.name)
            && let Some(s) = self.stack.take()
        {
            ctx.destroy(s.surface);
        }
        if self.osd.as_ref().is_some_and(|o| o.output == output.name)
            && let Some(o) = self.osd.take()
        {
            ctx.destroy(o.surface);
        }
        if self.idle {
            self.set_idle(ctx, true);
        }
    }

    fn draw(&mut self, text: &mut TextEngine, id: SurfaceId, canvas: &mut ui::Canvas) {
        let anim = self.anim();
        let ov_out = self.overview.as_ref().and_then(|o| o.surfaces.iter().find(|(s, _)| *s == id).map(|(_, n)| n.clone()));
        let sw = self.switcher.as_ref().filter(|s| s.surface == id).map(|s| s.output.clone());
        if let Some(out) = ov_out.or(sw) {
            let Some(mon) = self.view.monitors.iter().find(|m| m.name == out) else { return };
            let wp = self.wallpaper.clone().flatten();
            let p = crate::overview::WsPaint { view: &self.view, thumbs: &self.thumbs, wallpaper: wp.as_ref(), theme: &self.cfg.theme };
            match &self.switcher {
                Some(s) if s.surface == id => crate::switcher::paint(s, canvas, text, &p, mon, &self.cfg),
                _ => {
                    let pointer = self.overview.as_ref().and_then(|o| o.pointer).filter(|(s, _)| *s == id).map(|(_, p)| p);
                    let focused_ws = self.view.monitors.iter().find(|m| m.focused).map(|m| m.active_workspace.id);
                    crate::overview::paint(canvas, text, &p, mon, &self.cfg, pointer, focused_ws);
                }
            }
            return;
        }
        if let Some(s) = self.stack.as_ref().filter(|s| s.surface == id) {
            canvas.clear(ui::Color::rgba(0, 0, 0, 0));
            popup::ui::paint_ops(&s.ops, canvas, text);
            return;
        }
        if let Some(o) = self.osd.as_ref().filter(|o| o.surface == id) {
            crate::osd::paint(&o.shown, &self.cfg, text, canvas);
            return;
        }
        if let Some(o) = self.popup.as_ref().filter(|o| o.surface == id) {
            let px = ((self.cfg.bar.item_height as f32 - 8.0) * canvas.scale()).round() as u32;
            let logo = self.bars.iter_mut().find(|b| b.surface == o.bar).and_then(|b| b.logo(px));
            let m = model!(self, None);
            popup::paint(o, &m, logo, text, canvas);
            return;
        }
        if let Some(tip) = self.tooltip.as_ref().filter(|t| t.surface == Some(id)).map(|t| t.tip.clone()) {
            let m = model!(self, None);
            crate::tooltip::paint(&tip, &m, text, canvas);
            return;
        }
        if let Some(o) = self.popup.as_ref().filter(|o| o.shield == id) {
            if popup::is_dialog(&o.kind) {
                canvas.clear(ui::Color::rgba(0, 0, 0, 128));
            }
            return;
        }
        let join = self.popup.as_ref().and_then(|o| Some((o.bar, o.join(anim)?)));
        if let Some(b) = self.bars.iter_mut().find(|b| b.surface == id) {
            let model = model!(self, join);
            bar::paint(b, &model, text, canvas);
        }
    }

    fn key(&mut self, ctx: &mut Ctx<Self>, ev: KeyEvent) {
        if self.switcher.as_ref().is_some_and(|s| s.surface == ev.surface) {
            if !ev.pressed {
                if matches!(ev.keysym, Keysym::Alt_L | Keysym::Alt_R) && self.switcher.as_ref().is_some_and(|s| s.hold) {
                    self.switcher_confirm(ctx);
                }
                return;
            }
            match ev.keysym {
                Keysym::Escape => self.close_switcher(ctx),
                Keysym::Return | Keysym::KP_Enter | Keysym::space => self.switcher_confirm(ctx),
                Keysym::Left | Keysym::Up | Keysym::ISO_Left_Tab => self.switcher_step(ctx, -1, false),
                Keysym::Tab if ev.mods.shift => self.switcher_step(ctx, -1, false),
                Keysym::Right | Keysym::Down | Keysym::Tab => self.switcher_step(ctx, 1, false),
                _ => {}
            }
            return;
        }
        if self.overview.as_ref().is_some_and(|o| o.surfaces.iter().any(|(s, _)| *s == ev.surface)) {
            if ev.pressed && ev.keysym == Keysym::Escape {
                self.overview_toggle(ctx);
            }
            return;
        }
        if self.popup.as_ref().is_some_and(|o| o.surface == ev.surface) {
            self.popup_key(ctx, ev);
        }
    }

    fn modifiers(&mut self, ctx: &mut Ctx<Self>, surface: SurfaceId, mods: ui::Modifiers) {
        // Alt already up when focus arrives, or released later: switch.
        if !mods.alt && self.switcher.as_ref().is_some_and(|s| s.surface == surface && s.hold) {
            self.switcher_confirm(ctx);
        }
    }

    fn pointer(&mut self, ctx: &mut Ctx<Self>, ev: PointerEvent) {
        if self.overview.as_ref().is_some_and(|o| o.surfaces.iter().any(|(s, _)| *s == ev.surface)) {
            match ev.kind {
                PointerKind::Enter | PointerKind::Motion => {
                    let old = self.overview.as_ref().and_then(|o| o.pointer).map(|(s, _)| s);
                    if let Some(o) = self.overview.as_mut() {
                        o.pointer = Some((ev.surface, ev.pos));
                    }
                    if let Some(s) = old.filter(|s| *s != ev.surface) {
                        ctx.redraw(s);
                    }
                    ctx.redraw(ev.surface);
                }
                PointerKind::Press(ui::button::LEFT) => self.overview_click(ctx, ev.surface, ev.pos),
                PointerKind::Press(_) => self.overview_toggle(ctx),
                _ => {}
            }
            return;
        }
        if self.switcher.as_ref().is_some_and(|s| s.surface == ev.surface) {
            if matches!(ev.kind, PointerKind::Press(_)) {
                self.switcher_confirm(ctx);
            }
            return;
        }
        if self.stack.as_ref().is_some_and(|s| s.surface == ev.surface) {
            return self.stack_pointer(ctx, ev);
        }
        if self.popup.as_ref().is_some_and(|o| o.surface == ev.surface || o.shield == ev.surface) {
            return self.popup_pointer(ctx, ev);
        }
        let Some(bi) = self.bars.iter().position(|b| b.surface == ev.surface) else { return };
        let b = &mut self.bars[bi];
        let hovered = match ev.kind {
            PointerKind::Leave => None,
            _ => b.hit(ev.pos),
        };
        if hovered != b.hovered {
            b.hovered = hovered;
            ctx.redraw(b.surface);
        }
        let tip = match ev.kind {
            PointerKind::Press(_) => None,
            _ => hovered.and_then(|i| {
                let h = &b.hits[i];
                // Tray icons share a pill; anchor each icon's tip on the icon itself.
                h.tooltip.clone().map(|t| {
                    let a = if matches!(t, bar::Tip::Tray(_)) { h.rect } else { h.pill };
                    (t, a)
                })
            }),
        };
        let bar_surface = b.surface;
        self.hover_tooltip(ctx, bar_surface, tip);
        let b = &mut self.bars[bi];
        match ev.kind {
            PointerKind::Press(button) => {
                let Some(hit) = hovered.map(|i| &b.hits[i]) else { return };
                let anchor = hit.pill;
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
                    self.act(ctx, &a, at, bi, anchor);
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

    fn surface_closed(&mut self, ctx: &mut Ctx<Self>, id: SurfaceId) {
        if self.popup.as_ref().is_some_and(|o| o.surface == id || o.shield == id || o.bar == id) {
            self.destroy_popup(ctx);
        }
        self.bars.retain(|b| b.surface != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_flash() {
        let lua = focus_flash_lua("0xab", config::Color::rgba(0x12, 0x34, 0x56, 0x80));
        assert!(lua.contains("no_warps = true } }) hl.dispatch(hl.dsp.focus({ window = \"address:0xab\" }))"));
        assert!(lua.contains("value = \"rgba(123456ff)\""));
        assert!(lua.contains("value = \"unset\" })) end, { timeout = 400, type = \"oneshot\" })"));
    }
}
