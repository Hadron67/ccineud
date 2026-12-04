//! The main-side tick loop.
//!
//! `ccineud-main` implements [`MainHandler`] and is called by [`MainLoop`] on
//! the worker thread. Each tick: inbound messages and storage completions are
//! taken at the start, the handler runs, and outbound messages are delivered at
//! the end. [`Flow::Exit`] flushes submitted writes and ends the loop.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::error::{MainError, StorageError};
use crate::message::Message;
pub use crate::message::Outbox;
use crate::storage::{CompletionOrder, Storage, StorageEvent};

/// Whether the loop continues.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Flow {
    /// Keep going.
    Continue,
    /// Stop after this tick.
    Exit,
}

/// Configuration of the main loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MainConfig {
    /// Storage namespace; `[A-Za-z0-9._-]{1,63}`, not `.` or `..`.
    pub namespace: String,
    /// Explicit data directory; `None` uses the platform default.
    pub data_dir: Option<std::path::PathBuf>,
    /// Tick rate; defaults to 60 Hz. Never defines the simulation step.
    pub tick_hz: Option<u32>,
}

impl MainConfig {
    /// Configuration with a namespace and platform defaults.
    pub fn new(namespace: &str) -> MainConfig {
        MainConfig {
            namespace: namespace.to_owned(),
            data_dir: None,
            tick_hz: None,
        }
    }

    /// Validates the namespace.
    pub fn validate(&self) -> Result<(), MainError> {
        let name = &self.namespace;
        if name.is_empty() || name.len() > 63 {
            return Err(MainError::Init("namespace length must be 1..=63".to_owned()));
        }
        if name == "." || name == ".." {
            return Err(MainError::Init("namespace must not be . or ..".to_owned()));
        }
        if !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(MainError::Init(
                "namespace must be [A-Za-z0-9._-]".to_owned(),
            ));
        }
        Ok(())
    }

    /// Effective tick rate.
    pub fn tick_hz(&self) -> u32 {
        self.tick_hz.unwrap_or(60).clamp(1, 1000)
    }
}

/// The main-side handler: exactly one method, like `MainHandler::step`.
pub trait MainHandler {
    /// Runs one tick.
    fn step(&mut self, ctx: &mut MainCtx<'_>) -> Flow;
}

/// Everything the handler can see during one tick.
pub struct MainCtx<'a> {
    /// Messages received since the previous tick, in send order.
    pub messages: &'a [Message],
    /// Storage completions due this tick, in submission order.
    pub storage_events: &'a [StorageEvent],
    /// Monotonic time in seconds since start.
    pub time: f64,
    /// Wall-clock delta since the previous tick, unclamped.
    pub dt: f32,
    /// The storage service.
    pub storage: &'a mut Storage,
    /// Messages for the renderer, delivered at the end of the tick.
    pub outbox: &'a mut Outbox,
}

impl std::fmt::Debug for MainCtx<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MainCtx")
            .field("messages", &self.messages.len())
            .field("storage_events", &self.storage_events.len())
            .field("time", &self.time)
            .field("dt", &self.dt)
            .finish_non_exhaustive()
    }
}

/// Handle to a spawned main loop.
#[derive(Debug)]
pub struct MainHandle {
    inbound: mpsc::Sender<Message>,
    outbound: mpsc::Receiver<Message>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl MainHandle {
    /// Sends a message to the main loop. It is visible in the next tick.
    pub fn send(&self, message: Message) -> Result<(), MainError> {
        self.inbound
            .send(message)
            .map_err(|_| MainError::Init("main loop has ended".to_owned()))
    }

    /// Receives one message produced by the main loop, if any.
    pub fn try_recv(&self) -> Option<Message> {
        self.outbound.try_recv().ok()
    }

    /// Blocks until the main loop exits.
    pub fn join(mut self) -> Result<(), MainError> {
        match self.join.take() {
            Some(join) => join
                .join()
                .map_err(|_| MainError::Init("main thread panicked".to_owned())),
            None => Ok(()),
        }
    }
}

/// The main loop: owns the storage and drives the handler on its own thread.
#[derive(Debug)]
pub struct MainLoop {
    config: MainConfig,
}

impl MainLoop {
    /// Validates the configuration. No thread is started until `spawn`.
    pub fn new(config: MainConfig) -> Result<MainLoop, MainError> {
        config.validate()?;
        Ok(MainLoop { config })
    }

    /// The configuration.
    pub fn config(&self) -> &MainConfig {
        &self.config
    }

    /// Spawns the worker thread and starts ticking.
    pub fn spawn<H: MainHandler + Send + 'static>(
        self,
        mut handler: H,
    ) -> Result<MainHandle, MainError> {
        let (in_tx, in_rx) = mpsc::channel::<Message>();
        let (out_tx, out_rx) = mpsc::channel::<Message>();
        let config = self.config.clone();
        let mut storage = Storage::new(config.data_dir.clone(), &config.namespace)?;
        let tick_dt = Duration::from_secs_f64(1.0 / f64::from(config.tick_hz()));
        let join = std::thread::Builder::new()
            .name("ccineud-main".to_owned())
            .spawn(move || {
                let started = Instant::now();
                let mut last = started;
                let mut tick = 0u64;
                loop {
                    // Take the inbound messages and completions for this tick.
                    let mut messages = Vec::new();
                    while let Ok(message) = in_rx.try_recv() {
                        messages.push(message);
                    }
                    let now = Instant::now();
                    let dt = now.duration_since(last).as_secs_f32();
                    last = now;
                    let time = now.duration_since(started).as_secs_f64();
                    storage.set_tick(tick);
                    let events = storage.begin_tick();
                    let mut outbox = Outbox::new();
                    let flow = {
                        let mut ctx = MainCtx {
                            messages: &messages,
                            storage_events: &events,
                            time,
                            dt,
                            storage: &mut storage,
                            outbox: &mut outbox,
                        };
                        handler.step(&mut ctx)
                    };
                    for message in outbox.drain() {
                        if out_tx.send(message).is_err() {
                            return;
                        }
                    }
                    let exit = flow == Flow::Exit;
                    storage.end_tick(CompletionOrder::Fifo, exit);
                    if exit {
                        return;
                    }
                    tick += 1;
                    let elapsed = last.elapsed();
                    if elapsed < tick_dt {
                        std::thread::sleep(tick_dt - elapsed);
                    }
                }
            })
            .map_err(|error| MainError::Init(error.to_string()))?;
        let _ = StorageError::Unavailable;
        Ok(MainHandle {
            inbound: in_tx,
            outbound: out_rx,
            join: Some(join),
        })
    }
}
