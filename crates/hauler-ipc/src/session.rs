//! What a sandboxed `haulerd` asks of its session helper (`haulerd --session`), the process that
//! holds the session bus for it.
//!
//! The helper connects like any client and calls [`method::SESSION`](crate::method::SESSION). Its
//! connection then carries `event` notifications, as after `subscribe`, and `ask` notifications
//! ([`AskNote`]) for the few things haulerd can't do from inside its sandbox. The helper answers
//! each with [`method::ANSWER`](crate::method::ANSWER) on another connection.
//!
//! The list is short on purpose. haulerd reads what servers send it, so the helper trusts it with
//! nothing more than this: no program, argument or address of haulerd's choosing is ever run.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum Ask {
    /// Scan this file with oysterAV; answers a [`ScanReport`](crate::ScanReport).
    Scan { path: String },
    /// The `user:password` the keyring holds for this host; answers a string or null.
    FindLogin { host: String },
    /// Keep `user:password` for this host in the keyring.
    KeepLogin { host: String, pair: String },
    /// Show a plain desktop notification.
    Notice { summary: String, body: String },
    /// Suspend the computer, or power it off.
    Power { off: bool },
}

/// One question; `n` goes back with the answer.
#[derive(Clone, Serialize, Deserialize)]
pub struct AskNote {
    pub n: u64,
    #[serde(flatten)]
    pub ask: Ask,
}

/// The answer to question `n`: a value, or why there is none.
#[derive(Clone, Serialize, Deserialize)]
pub struct AnswerParams {
    pub n: u64,
    #[serde(default)]
    pub value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What the network monitor saw (`set_network`).
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct NetworkParams {
    pub online: bool,
    pub metered: bool,
}
