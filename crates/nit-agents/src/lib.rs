//! The coding agents nit works with, behind one trait ([`AgentDriver`]): Claude Code and Codex
//! through their own command-line tools, and any other through the Agent Client Protocol
//! ([`acp`]), with the ones nit knows by name in [`catalog`], and nit's own on an API key
//! ([`api`]). [`acp_agent`] is the other
//! direction: one of nit's agents served to an editor. Nothing here knows about a review.

pub mod acp;
pub mod acp_agent;
mod agent;
pub mod api;
pub mod catalog;
pub mod claude;
pub mod codex;
pub mod models_dev;
mod rpc;
pub mod transport;

pub use agent::{
    Access, AgentDriver, AgentError, AgentEvent, AgentSession, Auth, Credential, Decision, Effort,
    Failure, FailureClass, Item, ItemId, ItemKind, Model, Outcome, Probe, Request, RequestId,
    SessionConfig, Status, ToolServer, Turn, Usage,
};
