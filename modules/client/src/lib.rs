//! `ccineud-client`: the platform-independent client of ccineud.
//!
//! The client owns one connection to main, a mirrored workspace, the client
//! resource pack, the views and the widget shell. [`Client::main_loop`] is a
//! display frame, not a simulation tick: it decodes protocol messages, applies
//! them to the mirror, then routes input through the shell, draws the view and
//! the controls and flushes the session outbox. The display rate is the host's
//! decision; clock events only drive animations.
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
        todo!()
    }

    /// Replaces the session packet limits.
    pub fn set_limits(&mut self, limits: PacketLimits) {
        todo!()
    }

    /// Replaces the whole resource pack.
    pub fn set_resource_pack(&mut self, pack: ResourcePack) {
        todo!()
    }

    /// Runs one display frame in this fixed order:
    ///
    /// 1. apply control events (resize, connect, disconnect, clock);
    /// 2. decode protocol messages with the session; a decode failure goes to
    ///    `Shell::on_failure`;
    /// 3. route document messages to the workspace mirror and the rest to the
    ///    shell; a mirror divergence goes to `Shell::on_failure` as well;
    /// 4. `begin_frame`;
    /// 5. let the shell run input, view and UI for the frame;
    /// 6. `end_frame`;
    /// 7. send the session outbox, if any;
    /// 8. ask for another frame while an animation or a request is pending.
    ///
    /// The frame is not a simulation tick: the display rate is the host's.
    pub fn main_loop<H: ClientHost>(&mut self, host: &mut H, events: Vec<ClientEvent>) {
        todo!()
    }
}
