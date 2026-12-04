//! Render-side configuration.
//!
//! The render services themselves (`Platform`, `Window`, `Gfx`, `Text`,
//! `Audio`, `Event`) are not part of this pass: they are only used by
//! `ccineud-render`. The headless backend still accepts a `Config` so the
//! harness can describe a render instance.

/// Render-side configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Window title.
    pub title: String,
    /// Initial window size in logical points.
    pub size: (u32, u32),
    /// Minimum window size in logical points.
    pub min_size: (u32, u32),
    /// Whether the window is resizable.
    pub resizable: bool,
    /// Whether vsync is enabled.
    pub vsync: bool,
    /// Optional frame-rate cap (ignored on the web).
    pub max_fps: Option<u32>,
    /// Whether to initialise audio.
    pub audio: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            title: "ccineud".to_owned(),
            size: (1280, 720),
            min_size: (800, 600),
            resizable: true,
            vsync: true,
            max_fps: None,
            audio: true,
        }
    }
}
