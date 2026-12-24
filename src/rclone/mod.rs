//! Everything that talks to rclone.

pub mod heartbeat;
pub(crate) mod login_script;
pub(crate) mod obscure;
pub(crate) mod pinned_keys;
pub mod ssh_passwords;
pub mod system_ssh;

#[cfg(feature = "embedded")]
pub use librse::rclone::Embedded;
pub use librse::rclone::api;
pub use librse::rclone::{
    Backend, Description, FakeBackend, Http, Local, NoRclone, PlainHttp, Rcd, RpcError,
};

/// What librse reports of rclone, as rse says it.
pub fn said(local: &Local) -> String {
    match local {
        Local::ShutDown => tr!("rclone-shut-down"),
        Local::BadCall { error } => tr!("rclone-bad-call", error = error.as_str()),
        Local::BadJson { error } => tr!("rclone-bad-json", error = error.as_str()),
        Local::UnexpectedReply { method, error } => {
            tr!("rclone-unexpected-reply", method = method.as_str(), error = error.as_str())
        }
        Local::NoJobId { method } => tr!("rclone-no-jobid", method = method.as_str()),
        Local::Unreachable { url, error } => {
            tr!("rcd-unreachable", url = url.as_str(), error = error.as_str())
        }
        Local::BadReply { error } => tr!("rcd-bad-reply", error = error.as_str()),
    }
}

/// Why there is no rclone to start, as rse says it.
pub fn missing(why: &NoRclone) -> String {
    match why {
        NoRclone::NotInstalled => tr!("rclone-not-installed"),
        NoRclone::TooOld { program, version } => tr!(
            "rclone-too-old",
            program = program.as_str(),
            version = version.as_str(),
            oldest = librse::rclone::OLDEST_RCLONE
        ),
        NoRclone::NotStarted { program, error } => {
            tr!("rclone-not-started", program = program.as_str(), error = error.as_str())
        }
    }
}

/// Which rclone a backend calls, as rse says it.
pub fn described(description: &Description) -> String {
    match description {
        Description::Embedded => tr!("backend-embedded"),
        Description::Installed { program } => program.clone(),
        Description::Rcd { url } => tr!("backend-rcd", url = url.as_str()),
        Description::Other(other) => other.clone(),
    }
}

/// Has librse's errors said in rse's words from now on.
pub fn use_own_words() {
    librse::rclone::word_with(said);
}
