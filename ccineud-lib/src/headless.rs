//! Record-and-inject empty backend for integration tests and tools.
//!
//! `Headless` drives the main-side handler directly: a virtual clock injected
//! with [`Headless::set_clock`], an in-memory storage that can be read and
//! injected byte for byte, directed storage faults, and a trace of the
//! submission / completion / delivery order. Nothing here touches the real
//! clock, the file system, threads or the render side.

use crate::error::StorageError;
use crate::message::{Message, Outbox};
use crate::runtime::main::{Flow, MainCtx, MainConfig, MainHandler};
use crate::runtime::render::Config as RenderConfig;
use crate::storage::{
    CompletionOrder, EntryInfo, Storage, StorageEvent, StorageFault, StorageOpKind,
    StorageTraceEntry, StorageTracePhase,
};

/// The empty backend.
#[derive(Debug)]
pub struct Headless {
    storage: Storage,
    clock: (f64, f32),
    tick_index: u64,
    completion_order: CompletionOrder,
    pending: Vec<Message>,
    to_render: Vec<Message>,
    ended: bool,
}

impl Headless {
    /// Builds a headless backend with default render configuration.
    pub fn new(main: MainConfig) -> Headless {
        Headless::with_render(RenderConfig::default(), main)
    }

    /// Builds a headless backend with an explicit render configuration.
    ///
    /// The storage is always in-memory, regardless of `main.data_dir`.
    pub fn with_render(_render: RenderConfig, _main: MainConfig) -> Headless {
        Headless {
            storage: Storage::in_memory(),
            clock: (0.0, 0.0),
            tick_index: 0,
            completion_order: CompletionOrder::Fifo,
            pending: Vec::new(),
            to_render: Vec::new(),
            ended: false,
        }
    }

    // ---- clock ----

    /// Sets the time and delta for the next tick. Values are passed through
    /// unclamped; the handler owns clamping and pause semantics.
    pub fn set_clock(&mut self, time: f64, dt: f32) {
        self.clock = (time, dt);
    }

    /// The last injected clock.
    pub fn clock(&self) -> (f64, f32) {
        self.clock
    }

    /// Number of completed ticks (frames are not counted; there is no render
    /// side in this pass).
    pub fn tick_index(&self) -> u64 {
        self.tick_index
    }

    /// Whether the loop has exited.
    pub fn ended(&self) -> bool {
        self.ended
    }

    // ---- driving ----

    /// Queues a message from the renderer for the next tick.
    pub fn push_message(&mut self, message: Message) {
        self.pending.push(message);
    }

    /// Queues encoded message bytes for the next tick.
    pub fn push_bytes(&mut self, bytes: Vec<u8>) {
        self.pending.push(Message::new(bytes));
    }

    /// Runs one tick with no inbound messages.
    pub fn tick<H: MainHandler>(&mut self, handler: &mut H) -> Flow {
        let messages = std::mem::take(&mut self.pending);
        self.tick_with_messages(handler, &messages)
    }

    /// Runs one tick with the given inbound messages.
    pub fn tick_with_messages<H: MainHandler>(
        &mut self,
        handler: &mut H,
        messages: &[Message],
    ) -> Flow {
        if self.ended {
            debug_assert!(false, "tick after the loop exited");
            return Flow::Exit;
        }
        self.storage.set_tick(self.tick_index);
        let events = self.storage.begin_tick();
        let mut outbox = Outbox::new();
        let (time, dt) = self.clock;
        let flow = {
            let mut ctx = MainCtx {
                messages,
                storage_events: &events,
                time,
                dt,
                storage: &mut self.storage,
                outbox: &mut outbox,
            };
            handler.step(&mut ctx)
        };
        self.to_render = outbox.drain();
        let exit = flow == Flow::Exit;
        self.storage.end_tick(self.completion_order, exit);
        if exit {
            self.ended = true;
        }
        self.tick_index += 1;
        flow
    }

    /// Messages the last tick produced for the renderer.
    pub fn to_render(&self) -> &[Message] {
        &self.to_render
    }

    /// Messages the last tick produced, taken away.
    pub fn take_to_render(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.to_render)
    }

    // ---- storage ----

    /// Read-only view of the in-memory storage.
    pub fn storage(&self) -> StorageView<'_> {
        StorageView {
            storage: &self.storage,
        }
    }

    /// Direct-write view of the in-memory storage.
    pub fn storage_mut(&mut self) -> StorageMut<'_> {
        StorageMut {
            storage: &mut self.storage,
        }
    }

    /// Makes the next accepted request fail.
    pub fn fail_next_storage(&mut self, error: StorageError) {
        self.storage.fail_next(error);
    }

    /// Registers a persistent directed fault.
    pub fn fail_storage(&mut self, kind: Option<StorageOpKind>, key_prefix: Option<&str>, error: StorageError) {
        self.storage.fail_on(
            StorageFault {
                kind,
                key_prefix: key_prefix.map(str::to_owned),
            },
            error,
        );
    }

    /// Clears every fault.
    pub fn clear_storage_faults(&mut self) {
        self.storage.clear_faults();
    }

    /// Chooses how the backend reports completions within a tick.
    pub fn set_completion_order(&mut self, order: CompletionOrder) {
        self.completion_order = order;
    }

    /// The storage trace.
    pub fn storage_trace(&self) -> &[StorageTraceEntry] {
        self.storage.trace()
    }

    /// Takes and clears the storage trace.
    pub fn take_storage_trace(&mut self) -> Vec<StorageTraceEntry> {
        self.storage.take_trace()
    }
}

/// Read-only memory-storage view.
#[derive(Debug)]
pub struct StorageView<'a> {
    storage: &'a Storage,
}

impl StorageView<'_> {
    /// Reads a value; `Some(&[])` is distinct from `None`.
    pub fn get(&self, key: &str) -> Option<&[u8]> {
        self.storage.peek(key)
    }

    /// Every entry, sorted by key bytes.
    pub fn entries(&self) -> Vec<EntryInfo> {
        self.storage.memory_entries()
    }
}

/// Direct-write memory-storage view.
#[derive(Debug)]
pub struct StorageMut<'a> {
    storage: &'a mut Storage,
}

impl StorageMut<'_> {
    /// Injects bytes, bypassing the request/completion protocol. Illegal keys
    /// are rejected; no completion event is produced and nothing is traced.
    pub fn inject(&mut self, key: &str, bytes: &[u8]) -> Result<(), StorageError> {
        self.storage.inject(key, bytes)
    }
}

/// Keeps `StorageEvent` and `StorageTracePhase` part of the public surface:
/// harnesses pattern-match on them.
#[allow(dead_code)]
fn _event_types(_: &StorageEvent, _: &StorageTracePhase) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::CompletionOrder;

    struct Counter {
        ticks: u64,
        last_dt: f32,
        storages: Vec<usize>,
    }

    impl MainHandler for Counter {
        fn step(&mut self, ctx: &mut MainCtx<'_>) -> Flow {
            self.ticks += 1;
            self.last_dt = ctx.dt;
            self.storages.push(ctx.storage_events.len());
            if self.ticks == 2 {
                ctx.storage.write("files", b"x").unwrap();
            }
            Flow::Continue
        }
    }

    #[test]
    fn clock_is_injected_verbatim() {
        let mut headless = Headless::new(MainConfig::new("test"));
        let mut handler = Counter {
            ticks: 0,
            last_dt: 0.0,
            storages: Vec::new(),
        };
        headless.set_clock(1.5, 0.25);
        assert_eq!(headless.tick(&mut handler), Flow::Continue);
        assert_eq!(handler.last_dt, 0.25);
        headless.set_clock(2.0, f32::NAN);
        headless.tick(&mut handler);
        assert!(handler.last_dt.is_nan());
        assert_eq!(headless.tick_index(), 2);
    }

    #[test]
    fn storage_round_trip_takes_two_ticks() {
        let mut headless = Headless::new(MainConfig::new("test"));
        let mut handler = Counter {
            ticks: 0,
            last_dt: 0.0,
            storages: Vec::new(),
        };
        headless.tick(&mut handler);
        assert!(headless.storage().get("files").is_none());
        // The second tick submits the write; the backend executes it at the end
        // of that tick, so the bytes are visible immediately.
        headless.tick(&mut handler);
        assert_eq!(headless.storage().get("files"), Some(&b"x"[..]));
        // The completion event is delivered at the start of the next tick.
        assert_eq!(handler.storages.last().copied(), Some(0));
        headless.set_completion_order(CompletionOrder::Fifo);
        headless.tick(&mut handler);
        assert_eq!(handler.storages.last().copied(), Some(1));
    }

    #[test]
    fn injected_bytes_are_visible_without_a_completion() {
        let mut headless = Headless::new(MainConfig::new("test"));
        headless.storage_mut().inject("file.1", b"junk").unwrap();
        assert_eq!(headless.storage().get("file.1"), Some(&b"junk"[..]));
        assert!(headless.storage_mut().inject("File/1", b"x").is_err());
        assert!(headless.tick_index() == 0);
    }

    #[test]
    fn exit_discards_completions_but_keeps_writes() {
        struct Writer;
        impl MainHandler for Writer {
            fn step(&mut self, ctx: &mut MainCtx<'_>) -> Flow {
                ctx.storage.write("k", b"v").unwrap();
                Flow::Exit
            }
        }
        let mut headless = Headless::new(MainConfig::new("test"));
        let mut writer = Writer;
        assert_eq!(headless.tick(&mut writer), Flow::Exit);
        assert_eq!(headless.storage().get("k"), Some(&b"v"[..]));
        assert!(headless.ended());
        assert!(headless.to_render().is_empty());
    }
}
