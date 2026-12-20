//! Thin MCP adapter for Jiandu's unified `memory` tool.
//!
//! The wire contract is the current Bamboo `MemoryArgs` action enum. This crate
//! maps it directly onto [`jiandu_memory::memory_store::MemoryStore`] and exposes
//! a local stdio transport and a read-only loopback browser console.

mod args;
mod context;
mod handler;
mod server;
mod ui;

pub use args::{
    MEMORY_ACTIONS, MemoryActionOptions, MemoryArgs, MemoryToolClass, QueryFilters, SplitPiece,
    WriteOptions,
};
pub use context::{MEMORY_CONTEXT_META_KEY, MemoryError, MemoryExecutionContext};
pub use jiandu_memory::ProjectId;
pub use server::{
    MEMORY_SERVER_INSTRUCTIONS, MEMORY_TOOL_DESCRIPTION, MEMORY_TOOL_NAME, MemoryServer,
    memory_tool, serve_stdio,
};
pub use ui::{serve_desktop, serve_ui};
