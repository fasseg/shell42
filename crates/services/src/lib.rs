//! Machine-global services. Each module owns one source of state.

pub mod audio;
pub mod apps;
pub mod bluetooth;
pub mod claude;
pub mod labels;
pub mod logi;
pub mod network;
pub mod nm_agent;
pub mod power;
pub mod profiles;
pub mod runtime;
pub mod smetrics;
pub mod sys;
pub mod tray;

pub use runtime::{Services, Update};
