//! PipeWire audio state: sinks, sources, application streams, defaults, volume and mute.
//!
//! Monitoring runs a PipeWire main loop on its own thread (PipeWire objects are not `Send`).
//! Changes are applied with `wpctl`, which goes through WirePlumber's mixer API and therefore
//! keeps hardware routes in sync — writing node `Props` directly would not.

use crate::runtime::{Sink, Update};
use pipewire as pw;
use pw::spa::param::ParamType;
use pw::spa::pod::deserialize::PodDeserializer;
use pw::spa::pod::{Value, ValueArray};
use pw::types::ObjectType;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Sink,
    Source,
    /// Application playback stream.
    StreamOut,
    /// Application capture stream.
    StreamIn,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub id: u32,
    pub name: String,
    pub description: String,
    pub class: Class,
    pub app: Option<String>,
    /// Cubic volume as shown by wpctl/pavucontrol, 1.0 = 100 %.
    pub volume: f32,
    pub mute: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioState {
    pub available: bool,
    pub nodes: Vec<Node>,
    pub default_sink: Option<String>,
    pub default_source: Option<String>,
}

impl AudioState {
    fn default_of(&self, class: Class, name: &Option<String>) -> Option<&Node> {
        let of_class = || self.nodes.iter().filter(move |n| n.class == class);
        name.as_ref().and_then(|n| of_class().find(|x| &x.name == n)).or_else(|| of_class().next())
    }

    pub fn sink(&self) -> Option<&Node> {
        self.default_of(Class::Sink, &self.default_sink)
    }

    pub fn source(&self) -> Option<&Node> {
        self.default_of(Class::Source, &self.default_source)
    }
}

fn class_of(media_class: &str) -> Option<Class> {
    match media_class {
        "Audio/Sink" | "Audio/Duplex" => Some(Class::Sink),
        "Audio/Source" | "Audio/Source/Virtual" => Some(Class::Source),
        "Stream/Output/Audio" => Some(Class::StreamOut),
        "Stream/Input/Audio" => Some(Class::StreamIn),
        _ => None,
    }
}

/// Extracts (cubic volume, mute) from a `Props` pod.
pub fn parse_props(bytes: &[u8]) -> (Option<f32>, Option<bool>) {
    let Ok((_, Value::Object(obj))) = PodDeserializer::deserialize_any_from(bytes) else { return (None, None) };
    let (mut vol, mut mute) = (None, None);
    for p in obj.properties {
        match (p.key, p.value) {
            (pw::spa::sys::SPA_PROP_channelVolumes, Value::ValueArray(ValueArray::Float(v))) if !v.is_empty() => {
                let avg = v.iter().sum::<f32>() / v.len() as f32;
                vol = Some(avg.max(0.0).cbrt());
            }
            (pw::spa::sys::SPA_PROP_mute, Value::Bool(b)) => mute = Some(b),
            _ => {}
        }
    }
    (vol, mute)
}

/// `{"name":"alsa_output…"}` → the name.
fn parse_default(value: Option<&str>) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(value?).ok()?;
    v["name"].as_str().map(str::to_owned)
}

struct Inner {
    state: AudioState,
    sink: Sink,
    proxies: BTreeMap<u32, Box<dyn std::any::Any>>,
}

impl Inner {
    fn publish(&self) {
        (self.sink)(Update::Audio(self.state.clone()));
    }
}

fn session(sink: &Sink) -> Result<(), pw::Error> {
    let main_loop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main_loop, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;
    let inner = Rc::new(RefCell::new(Inner {
        state: AudioState { available: true, ..Default::default() },
        sink: sink.clone(),
        proxies: BTreeMap::new(),
    }));
    inner.borrow().publish();

    let ml = main_loop.downgrade();
    let _core_listener = core
        .add_listener_local()
        .error(move |id, _seq, res, msg| {
            log::warn!("pipewire: {res} {msg}");
            if id == pw::core::PW_ID_CORE
                && let Some(ml) = ml.upgrade()
            {
                ml.quit();
            }
        })
        .register();

    let reg_weak = registry.downgrade();
    let inner_g = inner.clone();
    let inner_r = inner.clone();
    let _reg_listener = registry
        .add_listener_local()
        .global(move |obj| {
            let Some(registry) = reg_weak.upgrade() else { return };
            let props = obj.props;
            match obj.type_ {
                ObjectType::Node => {
                    let Some(class) = props.and_then(|p| p.get("media.class")).and_then(class_of) else { return };
                    let get = |k: &str| props.and_then(|p| p.get(k)).map(str::to_owned);
                    let name = get("node.name").unwrap_or_default();
                    let description = get("node.description").or_else(|| get("node.nick")).unwrap_or_else(|| name.clone());
                    let Ok(node) = registry.bind::<pw::node::Node, _>(obj) else { return };
                    let id = obj.id;
                    let inner_p = inner_g.clone();
                    let listener = node
                        .add_listener_local()
                        .param(move |_, kind, _, _, pod| {
                            if kind != ParamType::Props {
                                return;
                            }
                            let Some(pod) = pod else { return };
                            let (vol, mute) = parse_props(pod.as_bytes());
                            let mut i = inner_p.borrow_mut();
                            let Some(n) = i.state.nodes.iter_mut().find(|n| n.id == id) else { return };
                            let before = (n.volume, n.mute);
                            n.volume = vol.unwrap_or(n.volume);
                            n.mute = mute.unwrap_or(n.mute);
                            if before != (n.volume, n.mute) {
                                i.publish();
                            }
                        })
                        .register();
                    node.subscribe_params(&[ParamType::Props]);
                    let mut i = inner_g.borrow_mut();
                    i.state.nodes.push(Node { id, name, description, class, app: get("application.name"), volume: 1.0, mute: false });
                    i.proxies.insert(id, Box::new((node, listener)));
                    i.publish();
                }
                ObjectType::Metadata => {
                    if props.and_then(|p| p.get("metadata.name")) != Some("default") {
                        return;
                    }
                    let Ok(md) = registry.bind::<pw::metadata::Metadata, _>(obj) else { return };
                    let inner_m = inner_g.clone();
                    let listener = md
                        .add_listener_local()
                        .property(move |subject, key, _type, value| {
                            if subject != 0 {
                                return 0;
                            }
                            let mut i = inner_m.borrow_mut();
                            match key {
                                Some("default.audio.sink") => i.state.default_sink = parse_default(value),
                                Some("default.audio.source") => i.state.default_source = parse_default(value),
                                // A clear-all (key None) resets both.
                                None => {
                                    i.state.default_sink = None;
                                    i.state.default_source = None;
                                }
                                _ => return 0,
                            }
                            i.publish();
                            0
                        })
                        .register();
                    inner_g.borrow_mut().proxies.insert(obj.id, Box::new((md, listener)));
                }
                _ => {}
            }
        })
        .global_remove(move |id| {
            let mut i = inner_r.borrow_mut();
            i.proxies.remove(&id);
            let n = i.state.nodes.len();
            i.state.nodes.retain(|x| x.id != id);
            if n != i.state.nodes.len() {
                i.publish();
            }
        })
        .register();

    main_loop.run();
    Ok(())
}

/// Monitors PipeWire on a dedicated thread, reconnecting with backoff.
pub(crate) fn spawn(sink: Sink) {
    let _ = std::thread::Builder::new().name("pipewire".into()).spawn(move || {
        pw::init();
        let mut backoff = Duration::from_secs(2);
        loop {
            if let Err(e) = session(&sink) {
                log::warn!("pipewire: {e}");
            }
            sink(Update::Audio(AudioState::default()));
            std::thread::sleep(backoff);
            backoff = (backoff * 2).min(Duration::from_secs(30));
        }
    });
}

/// `wpctl` arguments for the supported changes.
#[derive(Debug, Clone)]
pub enum AudioCmd {
    /// Cubic volume, 1.0 = 100 %.
    SetVolume { id: u32, volume: f32 },
    /// Relative change in percent points.
    Step { id: u32, percent: i32, limit: f32 },
    ToggleMute { id: u32 },
    SetDefault { id: u32 },
}

impl AudioCmd {
    pub fn args(&self) -> Vec<String> {
        match self {
            Self::SetVolume { id, volume } => vec!["set-volume".into(), id.to_string(), format!("{:.3}", volume.max(0.0))],
            Self::Step { id, percent, limit } => vec![
                "set-volume".into(),
                "-l".into(),
                format!("{limit:.2}"),
                id.to_string(),
                format!("{}%{}", percent.abs(), if *percent >= 0 { "+" } else { "-" }),
            ],
            Self::ToggleMute { id } => vec!["set-mute".into(), id.to_string(), "toggle".into()],
            Self::SetDefault { id } => vec!["set-default".into(), id.to_string()],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wpctl_args() {
        assert_eq!(AudioCmd::Step { id: 5, percent: -5, limit: 1.0 }.args(), ["set-volume", "-l", "1.00", "5", "5%-"]);
        assert_eq!(AudioCmd::ToggleMute { id: 7 }.args(), ["set-mute", "7", "toggle"]);
        assert_eq!(AudioCmd::SetVolume { id: 1, volume: 0.5 }.args(), ["set-volume", "1", "0.500"]);
    }

    #[test]
    fn defaults_and_fallback() {
        assert_eq!(parse_default(Some(r#"{"name":"alsa_output.x"}"#)).as_deref(), Some("alsa_output.x"));
        assert_eq!(parse_default(Some("garbage")), None);
        let n = |id, name: &str, class| Node { id, name: name.into(), description: name.into(), class, app: None, volume: 1.0, mute: false };
        let mut s = AudioState { nodes: vec![n(1, "a", Class::Sink), n(2, "b", Class::Sink), n(3, "m", Class::Source)], ..Default::default() };
        assert_eq!(s.sink().unwrap().id, 1);
        s.default_sink = Some("b".into());
        assert_eq!(s.sink().unwrap().id, 2);
        assert_eq!(s.source().unwrap().id, 3);
        assert_eq!(class_of("Stream/Output/Audio"), Some(Class::StreamOut));
        assert_eq!(class_of("Video/Source"), None);
    }
}
