//! Machine-global services. Each module owns one source of state.

pub mod audio;
pub mod apps;
pub mod claude;
pub mod labels;
pub mod logi;
pub mod network;
pub mod power;
pub mod runtime;
pub mod smetrics;
pub mod sys;
pub mod tray;

pub use runtime::{Services, Update};
