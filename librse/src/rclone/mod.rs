//! rclone, called through its rc interface: linked into the program as a static library
//! (the `rclone` feature), or an `rclone rcd` elsewhere reached over HTTP (`rcd`).

pub mod api;
mod backend;
#[cfg(feature = "rclone")]
mod ffi;

#[cfg(feature = "rclone")]
pub use backend::Embedded;
pub use backend::{Backend, Description, FakeBackend, Local, RpcError, word_with};
#[cfg(feature = "rcd")]
pub use backend::{Http, PlainHttp};
#[cfg(all(feature = "rclone", target_os = "linux", target_env = "gnu"))]
pub use ffi::wait_for_go;

/// The rclone version the `rclone` feature builds in.
pub const RCLONE_VERSION: &str = env!("RSE_RCLONE_VERSION");
