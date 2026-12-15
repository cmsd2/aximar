// Re-export from aximar-core for backward compatibility
pub use aximar_core::capture;
pub use aximar_core::commands;
pub use aximar_core::log;
pub use aximar_core::notebook;
pub use aximar_core::registry;

pub mod batch;
pub mod cell_list;
pub mod config;
pub mod http;
mod instructions;
mod params;
pub mod server;
mod simple_params;
pub mod simple_server;
