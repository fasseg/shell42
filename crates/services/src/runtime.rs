//! The async half of the shell: one small tokio runtime on its own thread. Services publish
//! `Update`s through a sink closure; the UI thread never blocks on D-Bus or the network.

use crate::{audio, bluetooth, clipboard, claude, logi, network, nm_agent, notify, power, profiles, smetrics, tlp, tray};
use futures_util::StreamExt;
use std::sync::Arc;
use std::time::Duration;
use zbus::MessageStream;

/// State snapshots pushed to the UI. Each replaces the previous snapshot of its kind.
#[derive(Debug, Clone)]
pub enum Update {
    Power(power::PowerState),
    Network(network::NetState),
    Claude(claude::Usage),
    Smetrics(smetrics::Smetrics),
    Tray(Vec<tray::Item>),
    Audio(audio::AudioState),
    Logi(logi::LogiState),
    Bluetooth(bluetooth::BtState),
    /// NetworkManager wants a password.
    Secret(nm_agent::SecretRequest),
    /// NetworkManager withdrew a request (close its dialog).
    SecretDone(u64),
    Profiles(profiles::Profiles),
    Tlp(tlp::Tlp),
    /// A TLP command failed (reason for the user).
    TlpFailed(String),
    Clipboard(Vec<clipboard::Entry>),
    /// A new or replacing notification.
    Notify(notify::Notif),
    /// A client closed a notification.
    NotifyClose(u32),
}

pub type Sink = Arc<dyn Fn(Update) + Send + Sync>;

/// Handle to the running services; dropping it does not stop them (they live as long as the
/// process).
pub struct Services {
    rt: tokio::runtime::Handle,
    tray: tokio::sync::mpsc::UnboundedSender<tray::TrayCmd>,
    smetrics: tokio::sync::mpsc::UnboundedSender<serde_json::Value>,
    claude: Arc<claude::Trigger>,
    logi: Arc<tokio::sync::Notify>,
    tlp: Arc<tokio::sync::Notify>,
    bt: tokio::sync::mpsc::UnboundedSender<bluetooth::BtCmd>,
    net_watch: Arc<network::Watch>,
    secrets: Arc<nm_agent::Pending>,
    nm_conn: Arc<tokio::sync::OnceCell<zbus::Connection>>,
    notifier: notify::Notifier,
    sink: Sink,
}

impl Services {
    pub fn start(cfg: &config::Config, sink: impl Fn(Update) + Send + Sync + 'static) -> std::io::Result<Self> {
        let claude_opts = claude::Options {
            interval: Duration::from_secs(cfg.claude.interval_s.max(30)),
            auto_refresh_token: cfg.claude.auto_refresh_token,
        };
        let claude_on = cfg.claude.enabled && cfg.bar.items.iter().any(|i| i == "claude");
        let smetrics_on = cfg.bar.items.iter().any(|i| i == "smetrics");
        let tray_on = cfg.bar.items.iter().any(|i| i == "tray");
        let bt_on = cfg.bar.items.iter().any(|i| i == "bluetooth");
        let tlp_on = cfg.bar.items.iter().any(|i| i == "tlp");
        let (tray_tx, tray_rx) = tokio::sync::mpsc::unbounded_channel();
        let (sm_tx, sm_rx) = tokio::sync::mpsc::unbounded_channel();
        let (bt_tx, bt_rx) = tokio::sync::mpsc::unbounded_channel();
        let bt_rx = Arc::new(tokio::sync::Mutex::new(bt_rx));
        let claude_trigger = Arc::new(claude::Trigger::default());
        let ct = claude_trigger.clone();
        let logi_trigger = Arc::new(tokio::sync::Notify::new());
        let lt = logi_trigger.clone();
        let tlp_trigger = Arc::new(tokio::sync::Notify::new());
        let tt = tlp_trigger.clone();
        let net_watch = Arc::new(network::Watch::default());
        let nw = net_watch.clone();
        let secrets = Arc::new(nm_agent::Pending::default());
        let sp = secrets.clone();
        let sink: Sink = Arc::new(sink);
        audio::spawn(sink.clone());
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("services")
            .enable_all()
            .build()?;
        let handle = rt.handle().clone();
        let notifier = notify::Notifier::new(handle.clone());
        let nf = notifier.clone();
        let own_sink = sink.clone();
        std::thread::Builder::new().name("services-rt".into()).spawn(move || {
            rt.block_on(async move {
                tokio::spawn(supervise("upower", sink.clone(), power::run));
                tokio::spawn(supervise("networkmanager", sink.clone(), move |s| network::run(s, nw.clone())));
                tokio::spawn(supervise("secret-agent", sink.clone(), move |s| nm_agent::run(s, sp.clone())));
                tokio::spawn(supervise("power-profiles", sink.clone(), profiles::run));
                tokio::spawn(supervise("notifications", sink.clone(), move |s| notify::run(s, nf.clone())));
                tokio::spawn(logi::run(sink.clone(), lt, Duration::from_secs(300)));
                if bt_on {
                    tokio::spawn(supervise("bluez", sink.clone(), move |s| bluetooth::run(s, bt_rx.clone())));
                }
                if tlp_on {
                    tokio::spawn(tlp::run(sink.clone(), tt));
                }
                if tray_on {
                    tokio::spawn(tray::run(sink.clone(), tray_rx));
                }
                if smetrics_on {
                    tokio::spawn(smetrics::run(sink.clone(), sm_rx));
                }
                if claude_on {
                    tokio::spawn(claude::run(sink.clone(), claude_opts, ct));
                }
                std::future::pending::<()>().await;
            });
        })?;
        Ok(Self { rt: handle, tray: tray_tx, smetrics: sm_tx, claude: claude_trigger, logi: logi_trigger, tlp: tlp_trigger, net_watch, secrets, nm_conn: Default::default(), notifier, sink: own_sink, bt: bt_tx })
    }

    /// Applies a NetworkManager change over D-Bus (fire and forget).
    pub fn network(&self, cmd: network::NetCmd) {
        let cell = self.nm_conn.clone();
        self.rt.spawn(async move {
            let conn = match cell.get_or_try_init(zbus::Connection::system).await {
                Ok(c) => c,
                Err(e) => return log::warn!("network: {e}"),
            };
            if let Err(e) = network::exec(conn, cmd.clone()).await {
                log::warn!("network {cmd:?}: {e}");
            }
        });
    }

    /// Reads clipboard history; arrives as `Update::Clipboard`.
    pub fn clipboard_list(&self, max: usize) {
        let sink = self.sink.clone();
        self.rt.spawn(async move {
            match clipboard::list(max).await {
                Ok(v) => sink(Update::Clipboard(v)),
                Err(e) => log::warn!("cliphist: {e}"),
            }
        });
    }

    /// Tells the client a notification closed (expired, dismissed); no-op before the server runs.
    pub fn notify_closed(&self, id: u32, reason: notify::CloseReason) {
        self.notifier.closed(id, reason);
    }

    /// Tells the client an action was invoked ("default" = clicked).
    pub fn notify_action(&self, id: u32, key: &str) {
        self.notifier.action(id, key);
    }

    /// Reads access points while `on` (the network popup is open).
    pub fn network_watch(&self, on: bool) {
        self.net_watch.set(on);
    }

    /// Answers a secret request; `None` cancels it.
    pub fn secret_answer(&self, id: u64, secret: Option<nm_agent::Secret>) {
        self.secrets.answer(id, secret);
    }

    pub fn profile(&self, name: String) {
        self.rt.spawn(async move {
            if let Err(e) = profiles::set(&name).await {
                log::warn!("power profile {name}: {e}");
            }
        });
    }

    /// Runs a TLP command (authorised by polkit), then re-reads its state.
    pub fn tlp(&self, cmd: tlp::TlpCmd) {
        let wake = self.tlp.clone();
        let sink = self.sink.clone();
        self.rt.spawn(async move {
            if let Err(e) = tlp::exec(cmd).await {
                sink(Update::TlpFailed(e));
            }
            wake.notify_one();
        });
    }

    /// Applies an audio change via `wpctl` (fire and forget).
    pub fn audio(&self, cmd: audio::AudioCmd) {
        self.rt.spawn(async move {
            match tokio::process::Command::new("wpctl").args(cmd.args()).kill_on_drop(true).status().await {
                Ok(s) if s.success() => {}
                Ok(s) => log::warn!("wpctl {:?}: {s}", cmd.args()),
                Err(e) => log::warn!("wpctl: {e}"),
            }
        });
    }

    /// Sends a raw command to the smetrics daemon (e.g. `{"cmd":"reconnect",…}`).
    pub fn smetrics(&self, cmd: serde_json::Value) {
        let _ = self.smetrics.send(cmd);
    }

    /// Fetches Claude usage now (if the last reading is older than a minute); with `token`,
    /// first lets Claude Code renew an expired token.
    pub fn claude_refresh(&self, token: bool) {
        self.claude.fire(token);
    }

    /// Runs a program with argv (no shell) and logs failures.
    pub fn run(&self, prog: &str, args: Vec<String>) {
        let prog = prog.to_owned();
        self.rt.spawn(async move {
            match tokio::process::Command::new(&prog).args(&args).kill_on_drop(true).output().await {
                Ok(o) if o.status.success() => {}
                Ok(o) => log::warn!("{prog}: {} {}", o.status, String::from_utf8_lossy(&o.stderr).trim()),
                Err(e) => log::warn!("{prog}: {e}"),
            }
        });
    }

    /// Re-reads Logi Bolt batteries now.
    pub fn logi_refresh(&self) {
        self.logi.notify_one();
    }

    /// Queues a BlueZ action; dropped if the bluetooth service is off.
    pub fn bluetooth(&self, cmd: bluetooth::BtCmd) {
        let _ = self.bt.send(cmd);
    }

    pub fn tray(&self, cmd: tray::TrayCmd) {
        let _ = self.tray.send(cmd);
    }

    pub fn runtime(&self) -> &tokio::runtime::Handle {
        &self.rt
    }
}

/// Restarts a service with backoff whenever it returns (bus restart, daemon crash).
async fn supervise<F, Fut>(name: &'static str, sink: Sink, f: F)
where
    F: Fn(Sink) -> Fut,
    Fut: Future<Output = zbus::Result<()>>,
{
    let mut backoff = Duration::from_secs(2);
    loop {
        match f(sink.clone()).await {
            Ok(()) => log::info!("{name}: stream ended, restarting"),
            Err(e) => log::warn!("{name}: {e}"),
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

/// Waits for the next message, then for `quiet` without further messages (debounce).
/// Returns false when the stream has ended.
pub(crate) async fn next_burst(stream: &mut MessageStream, quiet: Duration) -> bool {
    if stream.next().await.is_none() {
        return false;
    }
    loop {
        match tokio::time::timeout(quiet, stream.next()).await {
            Ok(Some(_)) => continue,
            Ok(None) => return false,
            Err(_) => return true,
        }
    }
}
