//! Hand-written bindings for the four functions librclone exports.
//!
//! `build.rs` checks `librclone.h` against the C declarations it keeps, and this file
//! against the Rust ones it keeps beside them, so a signature change in a new rclone
//! version fails the build instead of corrupting memory at run time.
//!
//! Go runs its packages' initialisation on a thread of its own from the moment the process
//! starts, at the same time as `main`; a call into a function it exports, from a thread not
//! already running Go code, waits for that to end (`cgocallbackg1` in Go's
//! runtime/cgocall.go, go1.27.3: it waits on `mainInitDoneChan` while `ncgo` is 0).

use std::ffi::{CStr, CString, NulError, c_char, c_int};
use std::fs::File;
use std::os::fd::FromRawFd;
use std::sync::{OnceLock, PoisonError, RwLock, TryLockError};

#[repr(C)]
struct RpcReturn {
    output: *mut c_char,
    status: c_int,
}

#[allow(unsafe_code)]
unsafe extern "C" {
    fn RcloneInitialize();
    fn RcloneFinalize();
    fn RcloneRPC(method: *mut c_char, input: *mut c_char) -> RpcReturn;
    fn RcloneFreeString(s: *mut c_char);
}

// The declarations above as the compiler resolves them, every type by its absolute path:
// a name that a `use … as`, a module or a macro made mean another type fails here, which
// `build.rs`, reading tokens, cannot see; and `build.rs` checks that this is still here as
// written. The struct's layout is C's for `{ char *output; int status; }`.
const _: () = {
    let _: unsafe extern "C" fn() = RcloneInitialize;
    let _: unsafe extern "C" fn() = RcloneFinalize;
    let _: unsafe extern "C" fn(*mut ::core::ffi::c_char, *mut ::core::ffi::c_char) -> RpcReturn =
        RcloneRPC;
    let _: unsafe extern "C" fn(*mut ::core::ffi::c_char) = RcloneFreeString;
    let _: fn(&RpcReturn) -> (&*mut ::core::ffi::c_char, &::core::ffi::c_int) =
        |r| (&r.output, &r.status);
    let pointer = ::core::mem::size_of::<*mut ::core::ffi::c_char>();
    ::core::assert!(::core::mem::offset_of!(RpcReturn, output) == 0);
    ::core::assert!(::core::mem::offset_of!(RpcReturn, status) == pointer);
    ::core::assert!(::core::mem::size_of::<RpcReturn>() == 2 * pointer);
    ::core::assert!(
        ::core::mem::align_of::<RpcReturn>() == ::core::mem::align_of::<*mut ::core::ffi::c_char>()
    );
};

static INIT: OnceLock<()> = OnceLock::new();

/// Whether rclone was shut down. Each call holds it for reading, and shutting down for
/// writing: none runs while rclone shuts down, and none after.
static FINALIZED: RwLock<bool> = RwLock::new(false);

/// Why an rc call was not made.
#[derive(Debug)]
pub enum CallError {
    /// The method or the input has a NUL byte, which a C string cannot hold.
    Nul(NulError),
    /// rclone was shut down.
    ShutDown,
}

impl From<NulError> for CallError {
    fn from(e: NulError) -> Self {
        Self::Nul(e)
    }
}

/// Initializes rclone once per process. Later calls do nothing.
#[allow(unsafe_code)]
pub fn initialize() {
    // SAFETY: `RcloneInitialize` takes no arguments; `OnceLock` guarantees a single call.
    INIT.get_or_init(|| unsafe { RcloneInitialize() });
}

/// Waits until Go has initialised its packages (see the module's documentation). Only
/// `i18n::set_system_messages` waits, on glibc.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)]
pub fn wait_for_go() {
    // SAFETY: `RcloneFreeString` is `C.free` (`librclone-rse/main.go`), and freeing a null pointer does
    // nothing (C11 7.22.3.3); as an exported function it first waits for Go's initialisation.
    unsafe { RcloneFreeString(std::ptr::null_mut()) }
}

/// Shuts rclone down; later calls are refused. While a call is still running it does
/// nothing, and later calls go on (`Embedded` refuses them itself): the process is about to
/// end anyway.
#[allow(unsafe_code)]
pub fn finalize() {
    let mut finalized = match FINALIZED.try_write() {
        Ok(finalized) => finalized,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    if !*finalized && INIT.get().is_some() {
        // SAFETY: rclone was initialized, and with the lock held for writing no `RcloneRPC` is
        // running; `finalized` makes every later `rpc` refuse. In rclone v1.75.2
        // `RcloneFinalize` only runs Go's garbage collector (`librclone/librclone.go`), so jobs
        // started with `_async` that are still running in Go are no matter either; a later
        // version that frees state would need them stopped first.
        unsafe { RcloneFinalize() }
    }
    *finalized = true;
}

/// Calls one rc method with a JSON input string and returns the HTTP-style status code
/// and the JSON output.
///
/// rclone's first access to its config file sets an environment variable through the C
/// library's `setenv` (Go's `os.Setenv` with cgo), without the lock Rust takes for the
/// environment: that first call must come before rse starts reading the environment from
/// other threads, as `setup_rclone` in `main.rs` makes it.
///
/// # Errors
/// [`CallError::Nul`] when `method` or `input` contains a NUL byte, and
/// [`CallError::ShutDown`] after [`finalize`].
#[allow(unsafe_code)]
pub fn rpc(method: &str, input: &str) -> Result<(i32, String), CallError> {
    initialize();
    let method = CString::new(method)?;
    let input = CString::new(input)?;
    let finalized = FINALIZED.read().unwrap_or_else(PoisonError::into_inner);
    if *finalized {
        return Err(CallError::ShutDown);
    }
    // SAFETY: both pointers are valid NUL-terminated strings that outlive the call, and Go
    // copies them (`C.GoString`, `librclone-rse/main.go`) and keeps neither. The lock held for reading
    // keeps `finalize` from running meanwhile.
    let ret = unsafe { RcloneRPC(method.as_ptr().cast_mut(), input.as_ptr().cast_mut()) };
    drop(finalized);
    let output = if ret.output.is_null() {
        String::new()
    } else {
        // SAFETY: Go gives the caller a NUL-terminated copy made with `C.CString` (`malloc`),
        // valid until it is freed below.
        let s = unsafe { CStr::from_ptr(ret.output) }.to_string_lossy().into_owned();
        // SAFETY: the pointer came from `RcloneRPC` and is freed exactly once, with the
        // `free` it was allocated for (`C.free` in `RcloneFreeString`).
        unsafe { RcloneFreeString(ret.output) };
        s
    };
    Ok((ret.status, output))
}

/// Opens a file of a remote for reading, by `rse/open` (librclone-rse/read/read.go) with
/// the JSON `input`: what [`rpc`] returns, and the file where rclone opened one.
///
/// # Errors
/// As [`rpc`].
#[allow(unsafe_code)]
pub fn open(input: &str) -> Result<(i32, String, Option<File>), CallError> {
    let (status, output) = rpc("rse/open", input)?;
    let fd = serde_json::from_str::<serde_json::Value>(&output)
        .ok()
        .filter(|_| status == 200)
        .and_then(|reply| reply.get("fd")?.as_i64())
        .and_then(|fd| i32::try_from(fd).ok())
        .filter(|fd| *fd >= 0);
    // SAFETY: the descriptor is the one `rse/open` has just made for this call
    // (`F_DUPFD_CLOEXEC`): it is open, and Go never uses or closes it, though the finished
    // job keeps its number in its output until it expires.
    let file = fd.map(|fd| unsafe { File::from_raw_fd(fd) });
    Ok((status, output, file))
}
