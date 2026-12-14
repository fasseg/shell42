//! Machine-global services. Each module owns one source of state.

pub mod apps;
pub mod audio;
pub mod bluetooth;
pub mod brightness;
pub mod claude;
pub mod clipboard;
pub mod labels;
pub mod logi;
pub mod network;
pub mod nm_agent;
pub mod notify;
pub mod pass;
pub mod power;
pub mod profiles;
pub mod runtime;
pub mod smetrics;
pub mod sys;
pub mod tlp;
pub mod tray;

pub use runtime::{Services, Update};
