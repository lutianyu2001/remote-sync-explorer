//! Everything that talks to rclone.

pub mod api;
mod backend;
#[cfg(feature = "embedded")]
pub(crate) mod ffi;
pub mod heartbeat;
pub(crate) mod login_script;
pub(crate) mod obscure;
pub(crate) mod pinned_keys;
pub mod ssh_passwords;
pub mod system_ssh;

#[cfg(feature = "embedded")]
pub use backend::Embedded;
#[cfg(feature = "rcd")]
pub use backend::Http;
pub use backend::{Backend, FakeBackend, RpcError};
