# Review of rse's unsafe code

- file: src/i18n.rs sha256:84a80bc42cdedf75ec5236855174a29fc7919a2a6eace9145a85dcd1383dfa63
- file: src/main.rs sha256:7b110cd9db7004a16d0eeeeb12bbb05ddddf6d946c4f51be9f2c134de7f6888c
- file: librse/src/rclone/ffi.rs sha256:ec085a652191f2fc3e4d5cf1c09ea03ee8360a25b85c4f6873f854d4443d63a9
- file: src/rclone/system_ssh.rs sha256:3a6e237069906953d6c6456b7245288214e4ea9881b16b1ecdbfccfb6fe48196
- file: src/signals.rs sha256:e5614d52a244e3a5d8afc7111ba5268da002566d414211731bfac0c041bb8809
- file: src/terminal.rs sha256:e320628d6a60ee286a0b6480d9e2e3ca4e86d4d068979ee085327f67bc75ff2f
- reviewer: ten independent reviewers, each given the code alone, without the findings of the others: three of the code as it was, then one of it changed and one of it as committed; later two of the `SIGWINCH` handler installed before Go's runtime, as written and as committed, and one of the check of the Rust declarations in `build.rs`; last one of the compiler's check of those declarations, and one of the pseudo-terminal opened close-on-exec on macOS and of the `SIGWINCH` handler in every mode; then, on 2026-11-23, the maintainer reviewed the five files changed since, whose `unsafe` blocks were the same but for `wait_for_go` built on glibc alone and the Go module's new name in two `// SAFETY:` comments; and on 2026-12-07 `src/main.rs`, changed since by the bookmarks file, the key mode and output that ends quietly on a closed pipe: its call of the `unsafe fn` and its two constructors are the same, and nothing new starts a thread before that call; and on 2026-12-16 `src/main.rs` and `src/rclone/system_ssh.rs`, changed since by changing a server's host, login scripts, the login's terminal and the keepalives of master connections: their `unsafe` blocks and `// SAFETY:` comments are the same, and the `pre_exec` closure of `in_a_session_of_its_own` also starts login scripts, in a session of their own as it does ssh; and on 2026-12-23 an eleventh independent reviewer `ffi::open`, new in `librse/src/rclone/ffi.rs`, and `src/rclone/system_ssh.rs`, changed since by handing reads on to the inner backend: its `unsafe` blocks are the same, as they are after the parameter added to that safe code on 2026-12-24; and on 2026-12-24 a twelfth `src/i18n.rs`, `src/main.rs` and `src/terminal.rs`, changed since by librse becoming a crate, `rse help` and the version atop the help, and all of `src/rclone/system_ssh.rs` and `ffi::open` again, with the length `rse/open` now takes; and on the same day a thirteenth `src/main.rs` and `src/rclone/system_ssh.rs`, changed since by a build without the embedded rclone starting the installed one, whose log a thread passes on, and by the encoding stated for sftp: their `unsafe` blocks are the same, and that thread starts after the call of the `unsafe fn`
- date: 2026-12-24
- commit: ae7fcf8

rse's `unsafe` code is calls with no safe form: into librclone, and `File::from_raw_fd` for a descriptor it opened
(`librse/src/rclone/ffi.rs`), `setlocale` and glibc's `bind_textdomain_codeset` (`src/i18n.rs`), `sigaction` and
signal-hook-registry's `register` (`src/signals.rs`), and two `CommandExt::pre_exec` closures
(`src/rclone/system_ssh.rs`, `src/terminal.rs`); `src/main.rs` calls the one `unsafe fn`, and places a constructor
with `#[unsafe(link_section)]`. Each reviewer checked every block and `// SAFETY:` comment against the sources:
librse/librclone-rse/main.go and rclone v1.75.2's librclone, the Go 1.27.3 runtime (cgo calls, package initialisation,
signal handling), glibc 2.39's headers and manual pages, POSIX, std's process code and the vendored rustix 1.1.5
(1.1.6 in the eleventh to thirteenth reviews), crossterm 0.29.0, signal-hook-registry 1.4.8, rpassword 7.5.4 and ureq
3.5.0, and for macOS Apple's Libc-1752.120.2 and xnu-12377.121.6; and the build's checks of the hand-written
declarations. They also traced the program under strace and gdb, and the integration tests, which all call into
librclone, ran under AddressSanitizer without an error.

## Verdict

Sound: no undefined behaviour reachable in the code as committed, and no false safety claim, within the known
limits below.

## Findings, and what was done

- **A safe public function set the C locale** (all three first reviews): `i18n::set` called `setlocale`, which glibc
  marks MT-Unsafe, with the rule "before starting threads" only in its documentation. The locale is now set by
  `i18n::set_system_messages`, an `unsafe fn` whose `# Safety` says so, called from one helper in `main.rs` before rse
  starts a thread.
- **Go's threads were said never to read the locale** (all three first reviews, seen under strace): in a c-archive,
  Go initialises its packages on a thread of its own beside `main`, and rclone's sftp, ftp and smb backends look up
  the current user then. `set_system_messages` now first calls a Go export that does nothing else
  (`RcloneFreeString(NULL)`), which waits for that initialisation to end (runtime/cgocall.go, `cgocallbackg1`).
- **Shutting rclone down rested on a promise of the callers** (all three first reviews): `ffi::finalize` was safe
  and said "the caller guarantees no further RPCs", which nothing enforced. Calls now hold a lock that shutting down
  takes for writing, without waiting, and are refused after it. In rclone v1.75.2 `RcloneFinalize` only runs Go's
  garbage collector, so nothing was unsound; the comments say so now.
- **crossterm's SIGWINCH handler ran on the thread's own stack** (one first review): Go requires every handler
  installed after it starts to use `SA_ONSTACK`, or one that lands on a Go thread runs on its small goroutine stack.
  `signals::on_alternate_stack` adds the flag to that handler once crossterm has installed it, and rse refuses to
  start if it finds none (fourth review); a test checks that the flags and mask are kept and the handler still runs.
- **ssh's `setsid` error was dropped** (all three first reviews): harmless today, as a fresh child is never a process
  group leader; it is checked now, and the closure is in a function of its own, so the rest of the caller no longer
  allows `unsafe`.
- **The build checked the C declarations, not the Rust ones** (first and fourth reviews): `build.rs` also checks
  that `ffi.rs` and `i18n.rs` still declare what it keeps beside the C declarations, `#[repr(C)]` included;
  `improper_ctypes` is denied, and so is an `unsafe fn` without a `# Safety` section (fifth review). It first
  matched them as text with `//` comments left out, which a copy in a `/* */` comment, a string or disabled code
  satisfied; it now reads the files as tokens, and each must have exactly the `extern` blocks, of any ABI, and the
  structs it lists, with the attributes before them. The seventh review tried 29 changes against it: those that
  alter a declaration failed the build (another ABI, a block moved out of reach or disabled, a field's type,
  `repr(packed)`), but a `use … as` or a module that renames a type, and a macro that writes or rewrites a
  declaration. Each file now also assigns its functions to function pointer types written by absolute paths
  (`::core::ffi::c_char`) and asserts the struct's layout, in a `const _` item `build.rs` requires as well; a second
  declaration of one of the functions with another signature is forbidden (`clashing_extern_declarations`, which no
  `allow` lifts); and `build.rs` fails on a C declaration in any other file of the package, a `#[path]` outside a
  test module, and an `extern crate` at a crate root. The ninth review found the lint only denied, so an `allow`
  let a macro's declaration through, the scan limited to two files, so an integration test could declare
  `RcloneRPC` anew, and that a `#[path]` could swap the file built for the one checked; each fails the build now.
- **crossterm's handler lacked `SA_ONSTACK` for a few microseconds at start-up** (left by the first reviews): a
  constructor ordered before Go's (`.init_array.00200` on Linux; `__mod_init_func` in object order on macOS) now has
  signal-hook-registry install the `SIGWINCH` handler with the flag, before any thread exists; crossterm's later
  registration reuses it, as the registry installs a signal's handler once. Seen in the binary's `.init_array` and under
  strace; a test checks the order on both systems in CI, by `SIGFPE` still having no handler when the constructor runs,
  which Go installs in its own (sixth and eighth reviews; the eighth found the first such test proved nothing, as Rust's
  std installs one for `SIGSEGV`).
- **On macOS the pseudo-terminal was open a moment without close-on-exec** (left by the first reviews):
  an ssh or rsync another thread started then inherited it. macOS's `posix_openpt` is `open("/dev/ptmx", flags)`
  (Libc-1752.120.2, stdlib/grantpt.c), and rustix leaves `O_CLOEXEC` out there; rse makes that call itself, with
  the flag, which xnu sets before the descriptor is visible to other threads (tenth review). The slave side and
  its copies were already close-on-exec (std's `open`, `F_DUPFD_CLOEXEC`).
- **No source for `ioctl(TIOCSCTTY)` after fork on macOS** (left by the first reviews): the comment now cites xnu's
  `ioctl` wrapper, which makes the system call and nothing else, and Apple's `login_tty`, which `forkpty` calls in the
  child.
- **The `SIGWINCH` handler in every mode** (left by the first reviews): the askpass helper cannot get the signal, as ssh
  runs in a session of its own with no controlling terminal; a prompt reads the terminal, which `SA_RESTART` restarts,
  and std and Go retry the calls it does not restart. The tenth review found one exception: on macOS a blocking
  `connect` interrupted by a signal fails, and std's retry then left an unconnected socket, so a window change while rse
  first reached a remote `--rcd` could stop it; it connects with a timeout now, through `poll`, which goes on. It also
  found the `on_alternate_stack` comment wrong in saying Rust's threads have an alternate stack: std sets them up only
  with its own `SIGSEGV` handler, which Go's comes before; corrected.
- **The constructor's order on macOS** (left by the first reviews): CI's macOS run of the test passed (commit a319ca2).
- **SAFETY comments that gave wrong or no reasons**: the owner of rclone's output (the caller, freed with `C.free`),
  why the `pre_exec` closures are async-signal-safe (raw system calls through rustix on Linux; nothing allocated, the
  errors included), and that rclone's first config access calls C's `setenv`, which is why it comes before rse starts
  threads.
- **A descriptor that rclone opened becomes a `File`** (eleventh review): `ffi::open` sends `rse/open` itself and
  takes over the descriptor of the reply, so no caller can pass one in. The Go side makes it for that call alone
  (`F_DUPFD_CLOEXEC`) and neither uses nor closes it. The comment now says that the finished job keeps the number in
  its output until it expires.
- **rclone's mount calls could close a descriptor that is not theirs** (eleventh review): nothing used the mounts,
  and they are no longer built in.
- **rclone reads its configuration at the first call, not at start-up** (eleventh review), which calls C's `setenv`:
  the documentation of `Embedded::new` says so to other programs that use librse.
- **`rse/open` was said to send at most `len` bytes** (twelfth review): rclone drops the limit for a file whose size
  the remote does not tell. No unsoundness, and librse's own copy stops at `len` itself; the documentation of
  `rse/open` and `Backend::open` says so now.
- **A musl cross build defaulted to a glibc compiler for cgo**: it uses `<arch>-linux-musl-gcc` now.

## Known limits

What the reviews pointed out and is left as it is, and why; none of it is work still to do.

- `build.rs` checks the files the package's Rust code is in, not what Cargo.toml makes of them: a `[lib] path`
  elsewhere, or a dependency renamed `core`, would get past it. Left so: both take a deliberate change to
  Cargo.toml, which a review of that change would see.
- On systems other than Linux, Android, FreeBSD, NetBSD and macOS the pseudo-terminal would be opened without
  close-on-exec and set so right after. Left so: rse is built for Linux and macOS only.
- An embedded build for musl is untested: Go's library start-up reads argc and argv from the constructor's
  registers, which musl may not pass. Left so: rse is not built for musl, by decision.
- `Embedded::rpc` called with `rse/open` directly leaks the descriptor. Left so: it is no unsoundness, and
  `Backend::open` is the way to read a file.
- The `# Safety` of `set_system_messages` names the locale alone, while setlocale(3) also excludes a concurrent change
  of the environment. Left so: rse has no other thread then, and no Go package was found that sets a variable as it
  initialises (twelfth review).
- The twelfth review read the code for Linux; what it says of macOS rests on the earlier reviews.
- `LANGUAGE`, when set, decides glibc's message language over the one rse sets. Left so: that is how gettext
  works, for every program.
