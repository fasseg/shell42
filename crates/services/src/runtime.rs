//! The async half of the shell: one small tokio runtime on its own thread. Services publish
//! `Update`s through a sink closure; the UI thread never blocks on D-Bus or the network.

use crate::{network, power};
use futures_util::StreamExt;
use std::sync::Arc;
use std::time::Duration;
use zbus::MessageStream;

/// State snapshots pushed to the UI. Each replaces the previous snapshot of its kind.
#[derive(Debug, Clone)]
pub enum Update {
    Power(power::PowerState),
    Network(network::NetState),
}

pub type Sink = Arc<dyn Fn(Update) + Send + Sync>;

/// Handle to the running services; dropping it does not stop them (they live as long as the
/// process).
pub struct Services {
    rt: tokio::runtime::Handle,
}

impl Services {
    pub fn start(sink: impl Fn(Update) + Send + Sync + 'static) -> std::io::Result<Self> {
        let sink: Sink = Arc::new(sink);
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
                std::future::pending::<()>().await;
            });
        })?;
        Ok(Self { rt: handle })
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
