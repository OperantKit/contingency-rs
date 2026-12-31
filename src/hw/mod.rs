//! Hardware Abstraction Layer for the contingency engine.
//!
//! A thin, synchronous I/O interface for reading response events from an
//! operant apparatus and delivering reinforcers / stimuli. The HAL is
//! deliberately decoupled from [`crate::schedule::Schedule`]: a session
//! runner is responsible for feeding [`Apparatus::poll_responses`]
//! output into `Schedule::step` and delivering any resulting
//! [`crate::types::Reinforcer`] payloads back to the apparatus.
//!
//! # Backends
//!
//! * [`VirtualApparatus`] — in-memory, fully deterministic; used by
//!   tests and offline simulation.
//! * [`serial_backend::SerialApparatus`] (feature `serial`) — line-oriented
//!   serial transport backed by the `serialport` crate.
//!
//! # Apparatus in another process
//!
//! [`wire`] has the messages between a host that runs the session and an
//! apparatus in another process. The host runs the schedule. The
//! `contingency-hil` binary (`src/bin/hil.rs`) is such an apparatus, made
//! of a [`VirtualApparatus`]; the Python `HilBridgeApparatus` is a host.
//! There is no [`Apparatus`] backend here that talks to one.
//!
//! # Error semantics
//!
//! All backends raise
//! [`ContingencyError::Hardware`](crate::errors::ContingencyError::Hardware)
//! for "not connected" conditions, unknown channel names, malformed I/O,
//! and transport-level failures. This matches the Python package's
//! design decision to fold `NotConnectedError` into the `Hardware`
//! variant rather than introducing a new error kind.

pub mod protocols;
pub mod virtual_apparatus;
pub mod wire;

#[cfg(feature = "serial")]
pub mod serial_backend;

pub use protocols::{Apparatus, ApparatusInfo, ApparatusStatus};
pub use virtual_apparatus::{LogKind, LogPayload, LoggedEvent, VirtualApparatus};

use crate::errors::ContingencyError;

/// Helper: construct a `Hardware` error for the "not connected" case.
///
/// Matches the Python package's `NotConnectedError` message prefix.
#[inline]
pub(crate) fn not_connected(name: &str) -> ContingencyError {
    ContingencyError::Hardware(format!("{name} is not connected"))
}
