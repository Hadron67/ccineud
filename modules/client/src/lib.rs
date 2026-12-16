//! `ccineud-client`: the platform-independent client of ccineud.
//!
//! The client owns one connection to main, the client resource pack and the
//! widget shell. Every open document is a `GameScreen` inside the shell's tab
//! host; the client keeps no workspace of its own. [`Client::main_loop`] is a
//! display frame, not a simulation tick: it decodes protocol messages, hands
//! them to the shell, then routes input through the widget tree and flushes the
//! session outbox. The host decides when a frame runs and the client never
//! requests another one; clock events only update the time the next layout pass
//! advances widget animations with.
//!
//! The crate never reads the clock, the file system or a socket and creates no
//! thread. Everything platform-specific is behind [`host::ClientHost`].

#![forbid(unsafe_code)]

pub mod gfx;
pub mod host;
pub mod input;
pub mod resources;
pub(crate) mod schematic;
pub mod session;
pub mod shell;
pub mod view;
pub mod workspace;

use ccineud_common::proto::buffer::PacketLimits;
use ccineud_common::registry::{ContentHash, ResourcePack};
use ccineud_resources::error::PackError;

use crate::gfx::Viewport;
use crate::host::{ClientEvent, ClientHost};
use crate::resources::Resources;
use crate::session::Session;
use crate::shell::Shell;

/// The client composition root.
pub struct Client {
    session: Session,
    resources: Resources,
    shell: Shell,
    viewport: Viewport,
    resource_archive: Option<Box<[u8]>>,
    resource_cache: Vec<(ContentHash, ResourcePack)>,
    current_interface: Option<ContentHash>,
    failed_interface: Option<ContentHash>,
}

impl Client {
    /// Builds a client around the given resource pack.
    pub fn new(resources: ResourcePack) -> Client {
        Client {
            session: Session::new(PacketLimits::default()),
            resources: Resources::new(resources),
            shell: Shell::new(),
            viewport: Viewport::default(),
            resource_archive: None,
            resource_cache: Vec::new(),
            current_interface: None,
            failed_interface: None,
        }
    }

    /// Builds a client from a resource-pack archive supplied by the host.
    ///
    /// Only the tables that do not depend on a behavior interface are loaded
    /// eagerly; symbol models are loaded and cached per behavior interface as
    /// documents arrive.
    pub fn from_archive(bytes: &[u8]) -> Result<Client, PackError> {
        let base = resources::load_resource_pack_base(bytes)?;
        let mut client = Client::new(base);
        client.resource_archive = Some(bytes.to_vec().into_boxed_slice());
        Ok(client)
    }

    /// Replaces the whole resource-pack archive.
    ///
    /// The new archive is loaded as the base pack first; a failure leaves the
    /// previous pack and its cached interface results untouched.
    pub fn replace_resource_archive(&mut self, bytes: &[u8]) -> Result<(), PackError> {
        let base = resources::load_resource_pack_base(bytes)?;
        self.resource_archive = Some(bytes.to_vec().into_boxed_slice());
        self.resource_cache.clear();
        self.current_interface = None;
        self.failed_interface = None;
        self.resources.replace(base);
        Ok(())
    }

    /// Replaces the session packet limits.
    pub fn set_limits(&mut self, limits: PacketLimits) {
        self.session.set_limits(limits);
    }

    /// Replaces the whole resource pack with an already built value.
    pub fn set_resource_pack(&mut self, pack: ResourcePack) {
        self.resources.replace(pack);
        self.resource_archive = None;
        self.resource_cache.clear();
        self.current_interface = None;
        self.failed_interface = None;
    }

    fn sync_resources(&mut self) {
        let Some(behavior) = self.shell.active_behavior() else {
            return;
        };
        let key = behavior.content_hash;
        if self.current_interface == Some(key) || self.failed_interface == Some(key) {
            return;
        }
        if let Some((_, pack)) = self.resource_cache.iter().find(|(hash, _)| *hash == key) {
            let pack = pack.clone();
            self.resources.replace(pack);
            self.current_interface = Some(key);
            return;
        }
        let Some(archive) = self.resource_archive.as_deref() else {
            return;
        };
        let loaded = resources::load_resource_pack(archive, behavior);
        match loaded {
            Ok(pack) => {
                self.resource_cache.push((key, pack.clone()));
                self.resources.replace(pack);
                self.current_interface = Some(key);
            }
            Err(_) => {
                self.failed_interface = Some(key);
            }
        }
    }

    /// Runs one display frame in this fixed order:
    ///
    /// 1. apply control events (resize, connect, disconnect);
    /// 2. decode protocol messages with the session; a decode failure goes to
    ///    `Shell::on_failure`;
    /// 3. hand every decoded message to `Shell::on_server_message`; a replica
    ///    divergence enters the read-only state and stops the frame;
    /// 4. `begin_frame`;
    /// 5. let the shell run input, view and UI for the frame;
    /// 6. `end_frame`;
    /// 7. send the session outbox, if any.
    ///
    /// The frame is not a simulation tick: the host decides when to call it, and
    /// the measure and layout passes inside the shell run on every call so that
    /// widget animations advance. The client never asks for another frame.
    pub fn main_loop<H: ClientHost>(&mut self, host: &mut H, events: Vec<ClientEvent>) {
        for event in &events {
            match event {
                ClientEvent::Resized(viewport) => self.viewport = *viewport,
                ClientEvent::Connected => {
                    self.shell.on_connected();
                }
                ClientEvent::Disconnected => self.shell.on_disconnected(),
                _ => {}
            }
        }

        let messages = match self.session.on_events(&events) {
            Ok(messages) => messages,
            Err(_) => {
                self.shell.on_failure("session error");
                Vec::new()
            }
        };
        for message in messages {
            if self.shell.on_server_message(message).is_err() {
                self.shell.on_failure("document state diverged");
                break;
            }
        }

        self.sync_resources();
        host.begin_frame(self.viewport);
        let viewport = self.viewport;
        self.shell
            .frame(host, viewport, &events, &self.resources, &mut self.session);
        host.end_frame();
        let outbox = self.session.take_outbox();
        if !outbox.is_empty() {
            host.send(&outbox);
        }
    }
}
