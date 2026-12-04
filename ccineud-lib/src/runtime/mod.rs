//! The two host loops: the render frame loop and the main tick loop.
//!
//! Only the main side is implemented in this pass. `FrameHandler` and the
//! render services (window, GPU, text, input, audio) belong to the render crate,
//! which is outside the current scope; `RenderConfig` stays here because the
//! headless backend takes it when it constructs both halves.

pub mod main;
pub mod render;

pub use main::{Flow, MainConfig, MainCtx, MainHandle, MainHandler, MainLoop};
pub use crate::message::Outbox;
pub use render::Config as RenderConfig;
