//! rclone, called through its rc interface: linked into the program as a static library
//! (the `librclone` feature), or an `rclone rcd` reached over HTTP, one of this program's
//! own ([`Rcd`]) or one already running ([`Http`]).

pub mod api;
mod backend;
#[cfg(feature = "librclone")]
mod ffi;
mod rcd;

#[cfg(feature = "librclone")]
pub use backend::Embedded;
pub use backend::{Backend, Description, FakeBackend, Local, RpcError, word_with};
pub use backend::{Http, PlainHttp};
#[cfg(all(feature = "librclone", target_os = "linux", target_env = "gnu"))]
pub use ffi::wait_for_go;
pub use rcd::{NoRclone, OLDEST_RCLONE, Rcd};

/// The rclone version the `librclone` feature builds in.
pub const RCLONE_VERSION: &str = env!("RSE_RCLONE_VERSION");

/// The encoding under which every rclone's sftp names files as the server does. rclone 1.76
/// and newer has another when none is given.
pub const SFTP_ENCODING: &str = "Slash,Del,Ctl,Dot";

/// The release `version` is of: `v1.60.1-DEV` → (1, 60). What is no version sorts first.
pub(crate) fn release(version: &str) -> (u32, u32) {
    let mut parts = version.trim_start_matches('v').split(['.', '-']).map(str::parse);
    match (parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor))) => (major, minor),
        _ => (0, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::release;

    #[test]
    fn versions_are_compared_as_numbers() {
        assert_eq!(release("v1.60.1-DEV"), (1, 60));
        assert!(release("v1.9.0") < release("v1.60.0"));
        assert!(release("v1.75.0-beta.1.abc") > release("v1.74.3"));
        assert_eq!(release("unknown"), (0, 0));
    }
}
