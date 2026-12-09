//! The tick context that is passed to every `tick` method in fields of [`crate::game::Game`]
//!
//! It works as a relay to pass messages between different subsystems

use crate::connection::ClientId;

pub struct TickContext {
    pub new_connections: Vec<ClientId>,
}
