//! Messages between a host that runs a session and an apparatus in
//! another process: one JSON object per line, told apart by `type`.
//!
//! The format is described in `docs/en/apparatus-wire.md`. The host runs
//! the schedule; the apparatus reports responses, presents reinforcers
//! and switches stimuli. These types only read and write lines. What
//! carries the lines (standard input and output, a TCP socket) is up to
//! the caller.
//!
//! ```
//! use contingency::hw::wire::{ApparatusMessage, HostMessage};
//!
//! let line = r#"{"type":"response","time":1.25,"operandum":"left"}"#;
//! let msg = ApparatusMessage::parse(line)?;
//! assert!(matches!(msg, Some(ApparatusMessage::Response { .. })));
//! assert_eq!(HostMessage::Stop.to_line(), "{\"type\":\"stop\"}\n");
//! # Ok::<(), contingency::ContingencyError>(())
//! ```

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::errors::{ContingencyError, Result};

/// A message from the host to the apparatus.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    /// Begin a session.
    Start {
        /// The host's name for the session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    /// Present a reinforcer now.
    Reinforcer {
        /// When the host decided it, in seconds on the host's clock.
        time: f64,
        /// The operandum that the reinforcer belongs to.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operandum: Option<String>,
        /// The device that presents it.
        channel: String,
        /// How long to present it, in seconds. `None` leaves it to the
        /// apparatus.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration: Option<f64>,
        /// [`Reinforcer::magnitude`](crate::types::Reinforcer::magnitude);
        /// 1.0 when `None`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        magnitude: Option<f64>,
        /// [`Reinforcer::label`](crate::types::Reinforcer::label);
        /// `"SR+"` when `None`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// Switch a stimulus on or off.
    Stimulus {
        /// When the host decided it, in seconds on the host's clock.
        time: f64,
        /// Stimulus name.
        stimulus: String,
        /// `true` for on.
        on: bool,
    },
    /// End the session.
    Stop,
}

/// A message from the apparatus to the host. `time` is in seconds on the
/// clock of the apparatus.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ApparatusMessage {
    /// The apparatus has started.
    Ready {
        /// When it started.
        time: f64,
    },
    /// A response on an operandum.
    Response {
        /// When the response occurred.
        time: f64,
        /// Operandum name.
        operandum: String,
    },
    /// The presentation of a reinforcer is over.
    ReinforcerDone {
        /// When it ended.
        time: f64,
        /// The device that presented it.
        channel: String,
    },
    /// The apparatus could not do what a line asked.
    Error {
        /// What went wrong.
        message: String,
    },
}

impl HostMessage {
    /// Every `type` of this direction.
    pub const TYPES: &'static [&'static str] = &["start", "reinforcer", "stimulus", "stop"];

    /// Read one line. `None` for a blank line and for a `type` that is
    /// not in [`Self::TYPES`], which a receiver ignores.
    ///
    /// # Errors
    ///
    /// `Hardware` if the line is not a JSON object with a `type`, if a
    /// required key is missing or of the wrong type, or if `duration` is
    /// negative.
    pub fn parse(line: &str) -> Result<Option<Self>> {
        let msg = parse(line, Self::TYPES)?;
        if let Some(Self::Reinforcer {
            duration: Some(d), ..
        }) = &msg
        {
            if *d < 0.0 {
                return Err(unreadable(line, format!("negative duration {d}")));
            }
        }
        Ok(msg)
    }

    /// The message as one line, `\n` included.
    pub fn to_line(&self) -> String {
        to_line(self)
    }
}

impl ApparatusMessage {
    /// Every `type` of this direction.
    pub const TYPES: &'static [&'static str] = &["ready", "response", "reinforcer_done", "error"];

    /// Read one line. `None` for a blank line and for a `type` that is
    /// not in [`Self::TYPES`], which a receiver ignores.
    ///
    /// # Errors
    ///
    /// `Hardware` if the line is not a JSON object with a `type`, or if a
    /// required key is missing or of the wrong type.
    pub fn parse(line: &str) -> Result<Option<Self>> {
        parse(line, Self::TYPES)
    }

    /// The message as one line, `\n` included.
    pub fn to_line(&self) -> String {
        to_line(self)
    }
}

fn unreadable(line: &str, why: impl std::fmt::Display) -> ContingencyError {
    ContingencyError::Hardware(format!("cannot read line {:?}: {why}", line.trim()))
}

fn parse<T: DeserializeOwned>(line: &str, types: &[&str]) -> Result<Option<T>> {
    if line.trim().is_empty() {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(line).map_err(|e| unreadable(line, e))?;
    let Some(ty) = value.get("type").and_then(Value::as_str) else {
        return Err(unreadable(line, "no `type`"));
    };
    if !types.contains(&ty) {
        return Ok(None);
    }
    serde_json::from_value(value)
        .map(Some)
        .map_err(|e| unreadable(line, e))
}

fn to_line<T: Serialize>(msg: &T) -> String {
    let mut line = serde_json::to_string(msg).expect("strings, numbers and booleans only");
    line.push('\n');
    line
}
