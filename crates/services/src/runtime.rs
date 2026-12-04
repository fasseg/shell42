//! The async half of the shell: one small tokio runtime on its own thread. Services publish
//! `Update`s through a sink closure; the UI thread never blocks on D-Bus or the network.

use crate::{audio, claude, network, power, smetrics, tray};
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
}

pub type Sink = Arc<dyn Fn(Update) + Send + Sync>;

/// Handle to the running services; dropping it does not stop them (they live as long as the
/// process).
pub struct Services {
    rt: tokio::runtime::Handle,
    tray: tokio::sync::mpsc::UnboundedSender<tray::TrayCmd>,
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
        let (tray_tx, tray_rx) = tokio::sync::mpsc::unbounded_channel();
        let sink: Sink = Arc::new(sink);
        audio::spawn(sink.clone());
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("services")
            .enable_all()
            .build()?;
        let handle = rt.handle().clone();
        std::thread::Builder::new().name("services-rt".into()).spawn(move || {
            rt.block_on(async move {
                tokio::spawn(supervise("upower", sink.clone(), power::run));
                tokio::spawn(supervise("networkmanager", sink.clone(), network::run));
                if tray_on {
                    tokio::spawn(tray::run(sink.clone(), tray_rx));
                }
                if smetrics_on {
                    tokio::spawn(smetrics::run(sink.clone()));
                }
                if claude_on {
                    tokio::spawn(claude::run(sink.clone(), claude_opts));
                }
                std::future::pending::<()>().await;
            });
        })?;
        Ok(Self { rt: handle, tray: tray_tx })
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
