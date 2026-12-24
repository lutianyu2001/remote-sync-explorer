# Security

How rse's own code is checked, and the decisions that keep secrets and files safe. How
the dependencies are checked is in [SUPPLY_CHAIN.md](SUPPLY_CHAIN.md).

## Audit

The tools and the nightly toolchain these need are pinned in `xtask/src/pins.rs`;
`cargo xtask setup` installs them, and each `cargo xtask <task>` checks them first and
runs heavy work one at a time under a memory limit (see Running the Audit below).
`cargo xtask outdated` says when a pinned version is due: a release a month newer, or
a known vulnerability in it; nothing is updated without the user's choice.

| Check | What it covers | Command |
|---|---|---|
| Lints | `unsafe` only in functions that allow it by name, one unsafe operation per block, each with a `// SAFETY:` comment; types C cannot take refused in `extern` declarations; no `unwrap`/`expect` | `cargo clippy --all-targets` |
| Review | Every Rust file with `unsafe` has a review in `audit/reviews/` whose sha256 matches the file as it is | `cargo xtask review` |
| AddressSanitizer | The integration tests, which call into librclone, built with AddressSanitizer: invalid memory accesses and leaks at run time (Linux) | `cargo xtask asan` |
| Unit and integration tests | Exhaustive checks of the parsers on short inputs; ssh logins against a private `sshd` | `cargo test` |
| Go vet and tests | rse's own rc calls in `librse/librclone-rse/` (reading a file from an offset, copies onto targets that cannot be appended to), against the local and memory backends | `cd librse/librclone-rse && go vet ./... && go test ./...` |
| Fuzzing | The parsers of untrusted text (below), against panics, hangs and broken invariants; `fuzz/` is a workspace of its own | `cargo xtask fuzz` |
| Kani | Proofs for every input: mouse hit-testing never overflows (3 s, 105 MiB); key names are never cut inside a character, up to 7 bytes (75 s, 1008 MiB) | `cargo xtask kani` |
| Miri | Undefined behaviour in the tests of the pure modules, dependencies included | `cargo xtask miri` |
| Branch coverage | Which branches the tests reach, to find decisions whose conditions are not each tested ([cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov), nightly) | `cargo xtask coverage` |
| Release build | `overflow-checks = true`: an integer overflow stops rse instead of wrapping | `cargo build --release` |

### Fuzzing

The targets in `fuzz/fuzz_targets/` need a nightly toolchain and
[cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz). They reach private parsers through
`src/fuzz.rs`, which is only built under `cargo fuzz`.

| Target | Input | Invariants |
|---|---|---|
| `address` | The address bar | An on-the-fly fs carries exactly the typed host, user and password, and no other option |
| `ssh_command` | sftp options from rclone.conf or a connection string | No value becomes an ssh option or another argument; rclone reads back exactly the intended command and options |
| `text` | Names and messages drawn in cells | Cutting and wrapping keep to the width (a line is wider only when one character is), lose no text and end; control characters, bidirectional marks and zero-width spaces are marked, and letters, digits and punctuation never are |
| `config` | `config.toml` | What is read writes back to the same settings |
| `secrets` | Obscured passwords, the password file, ssh's version | base64 decoding is the exact inverse of encoding; the password file and ssh's version are read without panicking |
| `rsync` | rsync's command line, from an sftp remote's ssh options and a transfer's paths; rsync's output; what a server's rsync would have another server run | No path becomes an rsync option, or is read as another server's or an rsync daemon's; rsync reads back exactly ssh's command and destination; the output is read the same however it comes in pieces, and the total is narrowed down to the true one; the other server is given `rsync --server` with a transfer's own options and rse's path, never an option or a program more |

```bash
cargo xtask fuzz 300 --no-record   # every target for five minutes, not recorded
cargo +<nightly> fuzz fmt ssh_command fuzz/artifacts/ssh_command/<crash>   # show a failing input
```

`<nightly>` is the toolchain pinned in `xtask/src/pins.rs`.

### Miri

```bash
cargo xtask miri
```

It runs the tests of the modules listed in `xtask/src/tasks/miri.rs` (`MODULES`), with
`MIRIFLAGS=-Zmiri-disable-isolation`, skipping `base64_round_trips_every_short_input`.

Isolation is off so that tests can read and write their temporary files and
`/dev/urandom`. The skipped test is too slow under Miri (it tries every input up to 2
bytes); the module names end in `::` so that no interface test whose name merely
contains one is picked up.

Tests that run processes, use sockets, wait on worker threads with timeouts (the
interface tests) or call rclone cannot run under Miri, nor can the FFI to librclone;
`librse/build.rs` checks the declarations in `librse/src/rclone/ffi.rs` against
`librclone.h`, and `build.rs` the one in `src/i18n.rs` against glibc's `libintl.h`.

## Running the Audit

These are kept apart from building and testing: none of them runs in `cargo build` or
`cargo test`, and none on a push: in CI they run in the Verify workflow, at each release
(see below). README's Security Audit section sums up what they cover.

They run through `cargo xtask`, a small program in `xtask/` that uses no crate rse
does not already depend on. It pins the tools and the nightly toolchain that fuzzing,
Miri and coverage need (Kani brings its own), so every machine and CI use the same
versions, and runs each heavy check in a systemd scope with a
memory limit (`RUST_XTASK_MEMORY`, 4G unless set; each Kani proof in a scope of its own),
one at a time: cbmc, Kani's solver, can take tens of gigabytes. The fuzz targets run
together in one scope, at most `RUST_XTASK_JOBS` at once (all unless set), limited to
`RUST_XTASK_FUZZ_MEMORY` (unless set, 1280M for each target running at once). Where
systemd gives no scope with a working memory limit, the heavy checks refuse to run;
`RUST_XTASK_NO_SCOPE=1` runs them without one, as CI does on machines of its own. With
`RUST_XTASK_PARALLEL=1` a task may start beside another when their limits together
leave 4G of the machine's memory, except Kani beside fuzzing.

The results are committed with the code, in `audit/<task>/`: the latest run of each task,
what it printed, when and on which commit it ran, how it ended (`run.txt`), the files it
read with a hash of each (`inputs.txt`), and its reports; the paths of the machine it ran
on are taken out. When the latest run failed, the last that succeeded is in
`audit/<task>/last_succeeded/`. A run needs a working tree without uncommitted changes,
since its result stands for a commit; `--no-record` runs on any tree, into
`target/audit/<task>/`, recording nothing; it is also needed to run some of the proofs
(`kani <proof>...`) or to fuzz for less than an hour, since such a run cannot stand for
the task (a longer one does, as CI's four hours). Each task ends with a line `xtask: <task>: succeeded`, `failed: ...`,
`skipped: ...` or `refused: ...` (a check before the run did not pass, and nothing ran or
was recorded). A result stands while the task succeeded with
the same tools and arguments on the same files it reads (documentation changes none, nor
do comments and layout: Rust files are compared as their tokens, doc comments included,
and TOML files as their values), and for `deny`, whose advisories are published daily, for
a day. `cargo xtask status` shows
which results stand, and `--if-needed` skips a task whose result does; `cargo xtask needed
<task> [args]` says why one needs a run (exit 0), or that it does not (exit 1).

### CI

The Verify workflow runs at each release (the release job starts it once the release is
published) the tasks whose length is known before they start or that are short: review,
deny, vet, geiger, asan, coverage and fuzz, four hours a target (`FUZZ_SECONDS`), all at once on a
runner's four cores, going on from the corpus of the last run; and Kani and Miri, which
take minutes here, with jobs that time out at 30 minutes. One new proof or test can take
them from seconds to hours, so after changing the proofs or what Miri tests, see how long
they take first, with `--no-record` on a workstation or by starting Verify by hand with the
tasks `kani miri`; one grown long is taken out of the release's tasks, and run in either
of those ways. Nothing in the
audit runs on a push. Each task runs in a job of its
own, and only if its committed result does not stand; the last job commits the results to
`audit/` on main (failures too, beside the last success), as results for the release's
commit, keeping any committed there since. As CI pushes to main, pull with
`git pull --rebase` before pushing, and never amend and force push what is published.

The Advisories workflow (`audit.yml`) runs `cargo xtask deny --no-record` and `cargo xtask
outdated --vulns` daily, and the full `outdated` weekly. It also writes README's badges
(`audit` and `pins` under its title, the tasks' at the start of its Security Audit
section) to the `badges` branch, replaced each time: daily, after each run of Verify, and
when started by hand. Each task's badge says whether its result in `audit/`
still stands for the code on main (green), is out of date (yellow), failed (red) or never
ran (grey); deny's shows that day's check; `audit` is the worst of them, and `pins` how
many pinned versions are due.

```bash
cargo xtask setup        # install the pinned tools and toolchain (once)
cargo xtask review       # every file with unsafe has a review of it as it is
cargo xtask deny         # sources, licenses and advisories of the dependencies
cargo xtask vet          # every dependency is audited
cargo xtask geiger       # unsafe code in the dependencies
cargo xtask miri         # undefined behaviour in the tests of the pure modules
cargo xtask asan         # the integration tests under AddressSanitizer
cargo xtask coverage     # which branches the tests reach
cargo xtask kani         # the proofs (Kani brings its own toolchain)
cargo xtask fuzz         # every fuzz target, an hour each
cargo xtask all          # the nine above in this order, each whatever the others did
cargo xtask status       # how each task last ran, and whether its result still stands
cargo xtask needed kani  # why kani needs a run; exits 1 when it does not
cargo xtask outdated     # pinned versions that are due for an update; asks which to take
```

The pinned versions change only on purpose. A tool is due for an update once a release
(not a pre-release, not yanked) is at least a month newer than the pinned one, so that
tools released every day do not ask every day; at once if the pinned version has a
known vulnerability (from OSV, which carries the RustSec advisories). The version
suggested is the newest that is a week old, not yanked, plain `x.y.z` and without a known
vulnerability; while there is none, a newer release is only mentioned, but a vulnerable
pinned version stays due (and `outdated` exits 2). The nightly
toolchain is due once a month old, and the one suggested is a week old, since a
nightly's regressions are mostly fixed within days. `cargo xtask outdated` asks about
each; the ones you take are written into `xtask/src/pins.rs` and installed (a nightly
lacking a component the tasks need gives way to the latest of the week before it that
has them all). Other tasks look by
themselves and say so in one line: for vulnerabilities daily, for releases weekly
(`RUST_XTASK_VULNS_EVERY` and `RUST_XTASK_RELEASES_EVERY`, in days; 0 looks every
run). The actions the workflows use are pinned to commits (`uses: owner/repo@<sha> #
vX.Y.Z`), and `outdated` checks them too, from their GitHub releases and OSV's GitHub
Actions advisories: one not pinned to a commit is due at once, and so, marked urgent, is
one whose tag no longer names the commit pinned. In CI, the Advisories workflow fails
daily on a vulnerability in a pinned tool or action, and weekly while any update is due.

Each Kani proof runs alone in its own scope; its time and peak memory (with the crate
already built) are in `audit/kani/harnesses.txt`, and README gives those of the run it
names.

## Decisions

- **`unsafe`.** The crate denies `unsafe_code`; the 15 blocks left are calls with no safe
  form, into librclone, `setlocale`, `sigaction` and signal-hook-registry (to have
  crossterm's `SIGWINCH` handler run on the alternate signal stack, as the embedded Go
  runtime requires, from a constructor that runs before Go's runtime starts) and
  `pre_exec`, each in a function that allows it by name, with the reason it is sound
  beside it. The `extern` blocks declaring the C functions, and the constructor's
  `link_section`, allow it by name too, and `build.rs` checks the blocks against the C
  headers and, token by token, against copies of them it keeps; beside each, the compiler
  checks the declarations as it resolves them against types written by absolute paths,
  which `build.rs` requires too, so that neither a renamed type nor a macro gets past.
  A precondition no code can
  check is an `unsafe fn` (`i18n::set_system_messages`), and the rest are enforced: no rc
  call runs while rclone shuts down, and setting the C locale first waits for Go's
  initialisation, which runs beside `main`. Each file with `unsafe` has a review in
  `audit/reviews/`, which `cargo xtask review` holds to the file as it is. File
  descriptors, `getuid` and `setsid` go through rustix's safe functions instead.
- **ssh questions.** A password or passphrase from rclone.conf, or a remembered one, goes
  only to ssh's own question for the server's account (`me@box's password:` or
  `(me@box) …`, `me@box` as `ssh -G` resolves it) or for the remote's `key_file`. A
  question for a jump host, or a server asking for a passphrase, is put to the user, and
  what they type is not remembered for the server. When the user changes the host of a
  remote that cannot be reached, its password or key from rclone.conf goes to the host
  they typed, as with `host=` in a connection string; the password of a server opened by
  address does not, and is asked for. rse adds no host key accepted for that host to the
  remote's `host_keys`.
- **Login scripts and the login's terminal.** A server's question reaches the user's
  login script only as an argument (`sh -c '<command> "$@"'`), never as shell text, with
  no input; the script is never asked about host keys, runs at most two minutes and is
  stopped with its process group when the login ends. The login's terminal shows a
  question with its control characters as spaces, so a server's words cannot drive the
  terminal rse runs in, and the clipboard is written only when the user drags over text.
- **Falling back to rclone's built-in ssh** after the system ssh fails, or for a remote
  with options only the built-in ssh honours, keeps checking the host key against ssh's
  `known_hosts` file. The built-in ssh checks none by itself, so otherwise blocking ssh
  would get an attacker past the check. A `UserKnownHostsFile none` in the ssh config
  becomes ssh's global file, or an empty one, since rclone reads `none` as no checking.
  A remote that pins its host keys falls back to rclone checking those pins. With `StrictHostKeyChecking no` or `accept-new` the fallback lets in a new
  server, as OpenSSH does, and checks one listed in any file ssh reads under any name it
  knows the server by (`host`, `HostName`, `HostKeyAlias`, with the port, hashed or
  not). It decides when it falls back, since `accept-new` adds servers meanwhile, and
  checks whenever it cannot tell. A changed key is refused, stricter than OpenSSH with
  `no`. An sftp remote under a `crypt`, `alias` or `union` remote is opened by
  rclone itself, as rclone always does, checking host keys only if that remote says so.
- **What a server can ask for.** Connections for transfers forward no agent, X11 or
  ports and run no local or remote command, whatever `~/.ssh/config` says, as OpenSSH's
  own sftp does; remotes with different settings for one account never share one. A
  cancelled question ends the login, so a server cannot keep asking, and so do two
  minutes without progress, not counting the user's answers, so a server that stalls
  cannot hold a remote and a worker. Ending a login ends what ssh started with it, such
  as a `ProxyCommand`.
- **The terminal.** Only when the user opens it does rse run a shell, on the local disk
  or on a server, and `-T` (`--no-terminal`) turns it off, so that none can be opened at
  all. It runs rse's start script (`src/terminal.rs`, quoted so every common login shell
  passes it to sh unchanged, the directory spelt in octal escapes), which starts the
  user's login shell; on a server through the master connection, forwarding nothing.
  What rse types into that shell on its own is a `cd` to the pane's directory: never for
  a name holding a control character, which could end the command early and run the
  rest, and only while the shell is in the foreground of its terminal, so never into a
  program it runs. The shell's output goes through vt100 (audited, see SUPPLY_CHAIN.md);
  rse answers only the device-attribute, status and cursor-position questions, never
  reports the window title or the clipboard, which a server could otherwise read back,
  and takes the start script's report only once, before anything the shell runs could
  forge it.
- **New host keys.** rse never tells ssh to accept a new host key by itself: ssh's own
  question, with the key's fingerprint, is shown in a dialog whose default is No.
- **ssh arguments.** A `host` or `user` starting with `-`, or any ssh setting holding a
  control character, is never passed to the system ssh. Algorithm lists (`ciphers`,
  `key_exchange`, `macs`, `host_key_algorithms`) are passed only when each entry is a
  name of letters, digits and `-_.@` starting with a letter or digit, so that none adds
  to, removes from or reorders ssh's own list (`+`, `-`, `^`).
- **Pinned host keys.** A remote's `host_keys` (with no `known_hosts_file`, which takes
  precedence, as in rclone) are written, each as `algo base64` checked as rclone checks
  it (the key's own type is the algorithm named), into a file of rse's own in the private
  socket directory, for any name of the server, since the file is that remote's alone.
  ssh checks the server against that file and nothing else
  (`GlobalKnownHostsFile=/dev/null`), learns no key after logging in
  (`UpdateHostKeys=no`), and, with `host_keys` alone, never asks
  (`StrictHostKeyChecking=yes`) and negotiates only the pinned keys' algorithms, unless
  the remote names its own. A server showing another key is an error, never a reason to
  fall back. With `pin_host_key`, a key for an algorithm with none pinned is asked about
  through the same dialog as any new server (`StrictHostKeyChecking=ask`; not before
  OpenSSH 8.4, which cannot ask, when rclone checks the pins instead); once accepted
  it is added to the remote's `host_keys` in rclone.conf (`config/update`), with those
  there, up to rclone's 16. An inline certificate (`pubkey`) is written to a file of its
  own beside them and given to ssh as `CertificateFile`, in place of `pubkey_file`.
- **Inline keys.** A remote's `key_pem`, a private key kept in rclone.conf, is handed
  to `ssh-add -` on its standard input and goes into an `ssh-agent` rse starts for that
  remote alone: it never goes into a file. The agent's socket is in the private socket
  directory, its path refused when ssh would read it otherwise (a `%`, `${`, quote or
  white space in it); only that remote's ssh commands are told of it (`IdentityAgent`),
  and they offer its key alone (`IdentitiesOnly`, with the public half, written next to
  the socket, as the identity). The agent runs `cat` on a pipe from rse as its command,
  so it ends within ten seconds of rse ending, also when rse is killed; ending normally,
  rse removes its socket at once. ssh-add's question for the key's passphrase is
  answered as ssh's question for a key file's: rclone.conf's `key_file_pass` once, then
  the user. Anything running as the user that finds the socket can have the agent sign
  with the key, as with the user's own agent; it cannot read the key out.
- **`--rcd`** refuses plain `http://` to anything but this machine, and requests to this
  machine never go through a proxy from `HTTP_PROXY` and the like, which would carry them
  on in clear; no redirect is followed. The password can come from `RCLONE_RC_PASS`,
  which other users cannot read in `ps`. Plain http to this machine still trusts every
  local user: one who takes the port before rclone does gets the password, so use
  https, or a port only rclone can have, on a shared machine.
- **The installed rclone** that a build without the embedded one starts listens on a free
  port of the loopback interface, with a random password it gets through its environment,
  not its command line. It is stopped when rse ends, also when rse is killed.
- **Obscured passwords** are read only from text exactly as `rclone obscure` writes it.
  rclone itself also reads text whose last base64 bits are not zero, or with line breaks in
  it; rse refuses such a value, which rclone never writes. From rclone.conf, it asks for
  the password instead and tells the user why.
- **Files.** The rclone log is created readable only by its owner (`0600`), and obscured
  passwords are left out of what rse writes to it. The ssh socket directory is `0700`
  and must belong to the user; the password file is `0600` and refused otherwise.
- **Socket directory.** It is `$XDG_RUNTIME_DIR/rse` where the system has one, since no
  other user can create anything there; `/tmp/rse-<uid>` could be created first by
  anyone. If it cannot be used, sftp falls back to rclone's built-in ssh still checking
  host keys, as when the system ssh fails, and rse shows why on startup.
- **Names from servers.** An entry listed as `.`, `..`, or with `/` or a NUL in its name
  is left out, with a message, since joined to the directory it would lead elsewhere.
  Control characters and the formatting characters with no glyph (bidirectional marks,
  zero-width spaces) are shown as `�` in names, paths, messages, ssh's questions and
  what rse prints after the interface closes, so a name cannot pass for another one
  that way, nor reach the terminal. The joiners U+200C and U+200D stay, for emoji and
  the scripts written with them, and so do look-alike letters from other scripts. The
  Go to field shows the address as it is typed.
- **The rclone log** is created in a directory of the user's own, never through a link,
  and only if it is a file of theirs. Without a log, rclone's messages go to /dev/null
  rather than onto the screen, where text from a server would arrive unmarked.
- **CI** runs with a read-only token. Jobs that run the project's code (building runs
  dependencies' build scripts and macros) cannot write and keep no credentials from the
  checkout; each workflow has one job that may write, which runs none of the code and
  restores no cache: in CI, publish creates the release from the archives the read-only
  release jobs built, which download the dependencies themselves instead of taking them
  from a cache other jobs fill; in Verify, record commits the results to `audit/` and
  nothing else; in Advisories, badges pushes only the badge files, each checked for the
  words and colours a badge can have. Actions are pinned to commits, and only GitHub's
  own are used.
- **Resumed transfers** (`librse/src/resume/`). A file is written under its name plus
  `.rse-partial` and renamed over the target only once complete, of the source's size,
  and with the source's contents: compared byte by byte when both are on this machine,
  else by a hash both sides have in common, where there is one; a mismatch copies it
  again from the start once, then fails. On sftp the hash is the server's own `md5sum`
  or `sha1sum`, run in a `/bin/sh` kept open for the copy (one for small files, one for
  large): each path is one quoted word, and of what comes back only a hash of the right
  length is taken. Where that shell gives none, rclone is asked for the hash.
  A job that leaves a partial file behind gives it the source's
  modification time; it is resumed only if the source still has that time (to the
  target's precision), it is no larger than the source, and its last 64 KiB (before the
  point resumed from) are the source's. So a source changed since, even in the middle
  at the same size, or a partial file left by a crash, with the time of its last write,
  is copied again from the start. Without a hash in common, a resumed file is not
  checked as a whole. On sftp a partial file is resumed from
  2 MiB before its end, where concurrent writes cut short may have left a hole. A
  partial file that is not a regular file, such as a link to some other file, is never
  written through: the copy fails (locally it is opened with `O_NOFOLLOW`; on sftp it
  is checked with `lstat` first). The sftp sessions for this run the remote's own `ssh`
  command with the sftp subsystem, as rclone does, so they are bound by the same ssh
  settings as rclone's. Each file copied at the same time has one, and a file of 32 MiB
  or more is read from a server over up to 4.
  A large file that rclone reads (256 MiB or more, `--multi-thread-cutoff`) comes to the
  local disk in parts over several connections, each written at its place. Where such a
  copy stops, the partial file is cut to where it is whole before it is given the
  source's time; after a crash it has not got that time, and is copied from the start.
  A file copied inside one such sftp remote is copied by the server itself, since sftp
  has no copy and the file would otherwise come down and go up again: librse runs
  the server's own `cp -p` through the same `ssh` command, when the server has
  `/bin/sh` (asked once a job), and copies through this machine when it has not. The
  command is a fixed sh script held to the rules of the machine's own `rm` and `mv`
  below: no single quote, `!` or backslash but before a digit, the two paths spelt in
  octal and given to `cp` after `--`. It writes the partial name, which it removes
  first, so that a link left there is replaced and never written through; a partial
  file there is not resumed. What `cp` wrote is checked and renamed as any other copy.
  The command's input is held open, and closing it ends `cp`, which is how a stopped
  job stops the copy on the server. The renamed copy then gets the permissions any other
  copy gets.
  Between the local disk and such sftp servers, librse gives what it writes the
  source's permissions (its nine read, write and execute bits, never set-id or sticky
  bits), less the target's umask unless the job keeps the source's; a file it replaces
  keeps its own. The umask is learnt by creating a file of a fresh random name with
  `O_EXCL` under the target's root, reading its mode and removing it. A file gets its
  permissions on the open partial file, before any byte is written, with read and write
  for its owner added until it is complete, so a private file is never readable by
  others on the way; links are never changed.
- **rsync** carries copies and moves only between the local disk and an sftp remote
  reached through the system ssh, or between two such remotes, and only when the server
  has an `rsync` of its own (`command -v rsync`, asked through the master connection);
  rse never ships or uploads one. With a server whose rsync is 3.1 or newer
  (`rsync --version`, asked once), the local rsync's remote shell is the command
  rclone's connections run, through the master
  connection and never asking (`BatchMode=yes`), so rsync makes no login of its own and
  is bound by the host key checks and the settings above. The paths come after `--`,
  and with `-s` reach the server's rsync without going through its shell; a server whose
  name rsync would read otherwise than ssh does, as a local path or another server, is
  left to rclone. A file rsync is stopped in the middle of is kept in `.rse-partial/`
  beside its target, and rclone's `*.rse-partial` files are never copied as the user's.
  Between two such remotes that both have `/bin/sh` and an `rsync`, the rsync of one,
  3.1 or newer (the target's where it can be), starts the transfer, and rse joins it to the
  other's `rsync --server` through the two master connections: neither server logs in
  to the other or learns how to, no agent is forwarded, and nothing is asked. The first
  rsync's remote shell is a fixed `cat` script on the ends of its own ssh session, so
  it starts no ssh, and both commands are scripts held to the rules of the machine's own
  `rm` and `mv` below, each argument spelt in octal. What the other server runs is never
  what the first one says: rse asks the first rsync once what command line it would
  hand its remote shell, takes from it only `--server`, `--sender` when the source is
  the other one, the short options of the transfer rse asked for with rsync's own
  letters after `e.`, `--log-format=X`, `--no-i-r` and the partial directory, and
  `--remove-source-files` only for a move, and gives up rsync for the pair at anything
  else; the path that follows is rse's own, after `.` and never an option. So a server
  that answers with something else gets rclone, not a command of its choosing on the
  other server, and the other server's rsync sends from, or receives into, only the
  place the user chose. What a receiving rsync does with the names a sender gives it
  inside that place is rsync's to check, as between this machine and a server.
  The local disk and a remote whose rsync is not 3.1 or newer (openrsync, which knows
  neither `-s` nor the options rsync passes on) are joined the same way, the local rsync
  starting the transfer, so the path still reaches the server's rsync as an argument
  of rse's own and never through the server's shell unquoted.
- **The machine's own `rm` and `mv`** carry out a delete, and a move to a name not taken,
  inside the local disk or one sftp remote reached through the system ssh, when the
  machine has `/bin/sh` (asked once, through the master connection); with
  `jobs.engine = "rclone"` they never run. The command is a fixed sh script handed to the
  login shell as `exec /bin/sh -c '…'`, with no single quote, `!` or backslash but before
  a digit in it, so sh, bash, zsh, fish and tcsh pass it on unchanged; the paths are spelt
  in octal escapes and reach `rm` and `mv` after `--`, as one argument each, so no name is
  read as an option, a second command or another path. A path that names nothing (the
  root, the login directory) gets no command. `mv` runs only after the script has seen
  that the target does not exist, link or not; between that look and the move another
  program can still create it, as with any `mv`. The command's input is held open by rse,
  and a watcher in the script ends `rm` or `mv` when it closes, so stopping the job stops
  the work on the server too; what was deleted or moved by then stays so.
  On such a remote without `/bin/sh` (an account let in for sftp only), a delete is
  carried out over sftp by rse itself, in a session of its own through the same master
  connection, with many requests under way at once. It takes nothing the server lists
  on trust: an entry called a directory is asked about again with `lstat`, which follows
  no link, before it is listed, so a link is removed and never what it leads to; a
  listed name that is not one path component (empty, `.`, `..`, with a `/` or a NUL) ends
  the removal, so nothing outside the entry is reached; and a path that names nothing
  (the root, the login directory) is never removed. A packet longer than 4 MiB ends it
  too.
  A copy inside one such remote (never inside the local disk), and a move there onto what
  the user chose to replace, are the server's own rsync when `rsync --version` there names
  rsync 3.1 or newer (asked once): the command line rse builds for rsync between two
  machines, with two paths of the server and no remote shell, each argument spelt in
  octal and passed as it is by a script held to the same rules, so the decisions on
  rsync's command line hold for it too. Stopping closes the command's input, on which the
  watcher ends rsync there, which keeps its partial file as it does here.
  On a server without such an rsync, a copy to a name not taken is the
  server's own `cp -RPp`, by a script held to the same rules. Unless the job keeps the
  source's permissions, the script then takes away from every entry of the copy but
  links the bits `umask -S` leaves out, before the copy is renamed. It copies links as links,
  never what they lead to, and writes under the name `.rse-copy.<the script's process
  number>` in the target's directory, which it renames to the target only once `cp` has
  succeeded and the script has seen again that the target does not exist; as with `mv`,
  another program can still create it between that look and the rename. Failed or
  stopped, the script removes that one name, which it built itself from the target's
  directory and never from an empty value. Stopping ends the script's whole process
  group, which sshd gives it alone. A job goes to `rm`, `mv` or `cp` only when rse has
  just seen its target free: one the user chose to overwrite, one started in overwrite
  mode and one going on after a pause go to the server's rsync, or stay with rclone,
  which has the server copy each file that differs (Resumed transfers, above).
- **Following the terminal.** Only while the user has tied a pane and its terminal
  together (off at every start): after a line typed into that terminal, rse asks where
  its shell is with a fixed script (`ps`, `readlink /proc/<pid>/cwd`, `lsof`), run through
  the master connection with only the shell's pid in it, a number the shell reported. The
  answer is a path the pane then lists, as if typed into its address bar: it is never run,
  and one with a control character in it is dropped.
- **The saved queue.** Unfinished jobs are kept in `$XDG_STATE_HOME/rse/queue.json`
  (else `~/.local/state/rse/`), in a directory created `0700`, written `0600` to a new
  file then renamed over the old one. A server opened by address is saved without its
  password, which the job takes again from the pane that opens the server. While rse
  runs it holds `queue.lock` (opened with `O_NOFOLLOW`), so a second rse neither takes
  the same jobs nor overwrites the file, and says so.
- **Conflicts.** Before a copy or move the target is listed again, even when a pane shows
  it, so a file that appeared there since the pane listed it is not overwritten without
  asking. The check is made when the operation is queued and again as each job starts
  or is retried, so a file that arrives while a job waits fails the job, as an error,
  and the user is asked; only what the user chose to overwrite starts unchecked. A
  listing cannot see a transfer in flight, so a job also waits while another that
  writes, moves or deletes an entry of its name in the same directory is under way or
  queued before it: two jobs never write one file at once, and the later one is checked
  after the earlier has ended. A rename lists its directory first, so its new name does
  not replace a file the pane did not show. What is left is a file that something else
  writes between the last listing and rclone's call, jobs whose entries nest (a
  directory, and a file copied into it), and the files inside a directory merged into
  one of its name. Overwrite mode, which the user turns on (it is off at every start)
  and a red row across the top of the screen shows, leaves the checks out but not the
  waiting.
- **Marks**, the cursor, drags and renames know an entry by its name and whether it is a
  directory, so choosing a file never acts on a directory of the same name next to it,
  as S3 allows.