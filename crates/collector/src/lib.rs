//! collector — reads local LLM tool usage and pushes it to llm-hub.

pub mod adapters;
pub mod application;
pub mod config;
pub mod errors;

pub use errors::FrameworkError;
