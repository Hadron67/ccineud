//! `ccineud-client`: the platform-independent client of ccineud.
//!
//! The client owns one connection to main, a mirrored workspace, the client
//! resource pack, the views and the widget shell. [`Client::main_loop`] is a
//! display frame, not a simulation tick: it decodes protocol messages, applies
//! them to the mirror, then routes input through the shell, draws the view and
//! the controls and flushes the session outbox. The host decides when a frame
//! runs and the client never requests another one; clock events only update the
//! time the next layout pass advances widget animations with.
//!
//! The crate never reads the clock, the file system or a socket and creates no
//! thread. Everything platform-specific is behind [`host::ClientHost`].

#![forbid(unsafe_code)]

pub mod document;
pub mod gfx;
pub mod host;
pub mod input;
pub mod resources;
pub mod session;
pub mod shell;
pub mod view;
pub mod workspace;

use ccineud_common::proto::buffer::PacketLimits;
use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::registry::ResourcePack;

use crate::document::ClientWorkspace;
use crate::gfx::Viewport;
use crate::host::{ClientEvent, ClientHost};
use crate::resources::Resources;
use crate::session::Session;
use crate::shell::Shell;

/// The client composition root.
pub struct Client {
    session: Session,
    workspace: ClientWorkspace,
    resources: Resources,
    shell: Shell,
    viewport: Viewport,
}

impl Client {
    /// Builds a client around the given resource pack.
    pub fn new(resources: ResourcePack) -> Client {
        Client {
            session: Session::new(PacketLimits::default()),
            workspace: ClientWorkspace::new(),
            resources: Resources::new(resources),
            shell: Shell::new(),
            viewport: Viewport::default(),
        }
    }

    /// Replaces the session packet limits.
    pub fn set_limits(&mut self, limits: PacketLimits) {
        self.session.set_limits(limits);
    }

    /// Replaces the whole resource pack.
    pub fn set_resource_pack(&mut self, pack: ResourcePack) {
        self.resources.replace(pack);
    }

    /// Runs one display frame in this fixed order:
    ///
    /// 1. apply control events (resize, connect, disconnect);
    /// 2. decode protocol messages with the session; a decode failure goes to
    ///    `Shell::on_failure`;
    /// 3. stop at the first document message with `Shell::on_failure`, because
    ///    the mirror is not implemented yet, and route the rest to the shell;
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
                    self.workspace = ClientWorkspace::new();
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
            if matches!(
                &message,
                ServerToClient::NewDocument { .. }
                    | ServerToClient::DocumentUpdate { .. }
                    | ServerToClient::CloseDocument { .. }
                    | ServerToClient::Frame { .. }
                    | ServerToClient::Diagnostics { .. }
            ) {
                // The mirror is not implemented in this round; applying the
                // message would reach `workspace::apply`, which is still a stub.
                self.shell.on_failure("document mirror is not implemented");
                break;
            }
            self.shell.on_server_message(message);
        }

        host.begin_frame(self.viewport);
        let viewport = self.viewport;
        self.shell.frame(
            host,
            viewport,
            &events,
            &self.workspace,
            &self.resources,
            &mut self.session,
        );
        host.end_frame();
        let outbox = self.session.take_outbox();
        if !outbox.is_empty() {
            host.send(&outbox);
        }
    }
}
