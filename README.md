# remote-sync-explorer

<p align="right">
    <strong>English</strong> | <a href="./README/README_CN.md">中文</a>
</p>

[![License](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](https://opensource.org/licenses/Apache-2.0)
[![Release](https://img.shields.io/github/v/release/lutianyu2001/remote-sync-explorer)](https://github.com/lutianyu2001/remote-sync-explorer/releases/latest)
[![Crates.io Version](https://img.shields.io/crates/v/rse)](https://crates.io/crates/rse)

[![CI](https://github.com/lutianyu2001/remote-sync-explorer/actions/workflows/ci.yml/badge.svg)](https://github.com/lutianyu2001/remote-sync-explorer/actions/workflows/ci.yml)
[![audit](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Faudit.json)](SECURITY.md#ci)
[![pins](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fpins.json)](xtask/src/pins.rs)

remote-sync-explorer (`rse`) is a dual-pane terminal file manager for the local disk,
remote servers and any [rclone](https://rclone.org) remote. Between the local disk and
an sftp server that has [rsync](https://rsync.samba.org), and between two such servers,
it transfers with rsync, so changed files send only what changed; everything else goes
through rclone. Interrupted
transfers go on from where they stopped wherever the target allows it.

## Table of Contents

- [Overview](#overview)
- [Features](#features)
- [Comparison](#comparison)
- [Security Audit](#security-audit)
- [Prerequisites](#prerequisites)
- [Installation](#installation)
- [Usage](#usage)
- [Which Program Does What](#which-program-does-what)
- [Configuration](#configuration)
- [Languages](#languages)
- [SFTP Through OpenSSH](#sftp-through-openssh)
- [Testing](#testing)
- [Compatibility](#compatibility)
- [Disclaimer](#disclaimer)
- [License](#license)
- [Author](#author)

## Overview

Each pane shows a location; copy, move, delete, rename and create directories between
them, with a transfer queue that shows live progress. rclone is compiled in as a static
library, so a release is a single binary called `rse`; rsync is the server's and your
system's own, never shipped with rse.

On the command line, [lftp](https://lftp.yar.ru/) already does this well, but I found no
terminal UI that I was really happy with, so I made one.

```text
╭───────╮╭───╮╭─[1] Address─────────────────────╮╭───╮╭────────╮╭───╮╭─[3] Address─────────────────────╮╭───╮
│ Local ││ ☆ ││ /home/sky/projects              ││ ↻ ││ smb:// ││ ☆ ││ nas:backup/2026                 ││ ↻ │
╰───────╯╰───╯╰─────────────────────────────────╯╰───╯╰────────╯╰───╯╰─────────────────────────────────╯╰───╯
╭─[2] Local──────────────────────────────────────────╮╭─[4] Remote──────────────────────────────────────────╮
│ Name ▲                        Size Modified        ││ Name ▲                         Size Modified        │
│ ..                                                 ││ ..                                                  │
│ rse/                         <DIR> 2026-10-19 12:00││ photos/                       <DIR> 2026-10-19 12:00│
│*huge.bin                    1.5 GB 2026-10-20 08:15││ notes.md                     4.1 KB 2026-10-20 08:15│
│*report-final-v3.pdf         2.4 MB 2026-10-20 08:15││ report-final-v2.pdf          2.3 MB 2026-10-20 08:15│
│ very-long-file…ng.tar.gz     12 MB 2026-10-20 08:15││                                                     │
│                                                    ││                                                     │
│                                                    ││                                                     │
│                                                    ││                                                     │
│                                                    ││                                                     │
│ very-long-file-name-that-needs-shortening.tar.gz   ││ refreshed at 14:03:27 · 1 new                       │
╰─────────────────────────────────────────[2 marked]─╯╰─────────────────────────────────────────────────────╯
╭─[5] Transfers─────────────────────────────────────────────────────────────────────────────────────────────╮
│ 1 running · 1 queued                                                                                      │
│   copy report-final-v3.pdf → nas:backup/2026                                                      queued ✕│
│   copy huge.bin → nas:backup/2026                                    ██████░░░░░░  48%    52 MB/s   0:16 ✕│
│                                                                                                           │
╰───────────────────────────────────────────────────────────────────────────────────────────────────────────╯
 F2 Rename  F5 Copy  F6 Move  F7 Mkdir  F8 Delete  F9 Remote  / Filter  ? Help  F10 Quit       x.x.x  rclone
 copy 2 items queued
```

The two panes, the F keys along the bottom and many of the keys themselves (Tab, F5 to
F8, Ctrl+U, Ctrl+O, F10) will look familiar to users of
[Midnight Commander](https://midnight-commander.org) (mc). rse was not modelled on it:
when we first designed rse we did not know mc existed, and came across it only later, by
chance. Good designs, it seems, think alike. Not every key is the same, though:
[Keys](#keys) lists rse's keys with mc's beside them. If your fingers know
[vifm](https://vifm.info) instead, switch to [vi mode](#vi-mode): its keys are vifm's
(`j` `k`, `gg` `G`, `dd`, `cw`, `:cd`, `/` search, counts such as `5j`).

## Features

- **Remotes**: browse the local disk and every remote in your `rclone.conf`; nothing has
  to be added to the rclone config.
- **Servers by address**: `sftp://`, scp's `me@box:/path`, `ftp://`, `smb://` and
  `webdav://` open without a remote in `rclone.conf`.
- **File operations**: copy, move, delete, rename, new directory. Moves and deletes are
  always confirmed, including drag and drop. Overwrites are asked about unless overwrite
  mode is on: the target is checked when an operation is queued and again as each
  transfer starts, and two transfers never write one file at once. Entries that have
  left the source since the pane listed them are named before anything is done.
- **Two sets of keys**: by default mc's F keys with single letters, which the config file
  can change; or vi mode, compatible with vifm's keys, `:` commands and `/` search.
- **Two engines**: rsync between the local disk and an sftp server reached through the
  system ssh that has `rsync` (delta transfer, through the same login), rclone for
  everything else. Between two such servers the rsync of one talks to the rsync of the
  other through rse, over the logins rse already has: neither server logs in to the
  other, no agent is forwarded, and a tree of many small files goes as one stream
  instead of a round trip per file. A delete, or a move to a name not taken, inside the local disk or one
  such server is that machine's own `rm -rf` or `mv`, one command instead of rclone's
  round trip for every file. A server that runs no command (an account let in for sftp
  only) has no `rm` to ask for: there rse removes a directory over sftp itself, with up
  to 64 requests under way at once in one session, where rclone sends one per
  connection and waits for its answer.
  A copy inside one such server, and a move onto what is
  already there, never leave the server, where rclone would download every file and
  upload it again: the server's own rsync (3.1 or newer) carries them out, with progress,
  resuming and the same merging as between two machines; a server without it copies to a
  name not taken with its own `cp`, and merges into what is there file by file, each
  copied by the server's `cp` too, when it has a shell. The bottom row names
  the engine of copies between the two panes.
- **Resumed transfers**: a stopped file goes on from where it stopped, with rsync, and
  with rclone when the target is the local disk or an sftp server reached through the
  system ssh (downloads to the local disk resume from any remote). Identical files are
  skipped.
- **Large downloads**: over up to 4 connections at once; [how fast copies
  are](docs/performance.md) beside rclone's own.
- **Transfer queue**: jobs run concurrently with bytes, speed and time left, the newest
  first, and can be cancelled or retried one by one, or done again once done (marked
  *(redone)*); a double click on one shows when it was queued and ended, and when each
  redo ran and whether it succeeded. A job that fails is tried again by
  itself, with a wait that doubles each time; one that still fails turns the window red
  and asks whether to retry it now, in chunks the target puts together, or later. A job runs while the panes show both of its ends
  (the one it deletes in, for a delete); opening another place in a pane pauses it, and
  coming back goes on. Unfinished jobs are kept for the next start. Leaving or quitting
  while a transfer that cannot resume runs names the files that would start over first.
- **Mouse**: click, double click, wheel, scrollbar, Ctrl+click or right click to mark,
  Alt+click to mark a range, drag to
  copy or move.
- **SFTP through OpenSSH**: `~/.ssh/config` (ProxyJump, certificates, hardware keys)
  applies, with one shared login per server.
- **Terminal**: Ctrl+O opens your shell under the active pane, in its directory: on the
  local disk, or on a server through the same ssh login; each pane has its own, and
  Ctrl+S (or the `⇅` button) keeps it and its pane in the same directory, whichever of
  the two moves.
- **Languages**: English and Simplified Chinese, following the system locale.

## Comparison

rse beside the programs closest to it, each as its documentation describes the version
named (checked on 2026-12-05). "FUSE" means the program reaches the server only through a
file system mounted with FUSE (sshfs, curlftpfs and the like), which you set up yourself.

| | rse | [lftp](https://lftp.yar.ru/) 4.9.3 | [mc](https://midnight-commander.org) 4.8.33 | [vifm](https://vifm.info) 0.14.5 | [termscp](https://github.com/veeso/termscp) 1.2.3 | [yazi](https://github.com/sxyazi/yazi) 26.9.1 | [far2l](https://github.com/elfmz/far2l) 2.9.1 |
|---|---|---|---|---|---|---|---|
| Interface | TUI | command line | TUI | TUI | TUI | TUI | TUI |
| Two panes | yes | no | yes | yes | yes | no (tabs) | yes |
| SFTP | yes | yes | yes | FUSE | yes | yes | yes |
| FTP | yes | yes | yes | FUSE | yes | no | yes |
| SMB | yes | no | no | FUSE | yes | no | yes |
| WebDAV | yes | HTTP only | no | FUSE | yes | no | yes |
| S3 and cloud storage | every rclone backend (S3, Google Drive, OneDrive, …) | no | S3, through a script | FUSE | S3, Google Cloud Storage | no | S3 |
| SFTP through OpenSSH and `~/.ssh/config` | yes | yes | `sh://` only | through sshfs | own SSH library, reads a config file | no | through libssh |
| Transfers in the background while you browse | yes, with a queue | yes (`&`, `queue`) | copy and move | yes (`:copy &`) | progress panel | yes | yes |
| rsync delta transfer | yes | no | no | no | no | no | no |
| vi keys | vi mode | — | optional keymap file | yes | no | yes | no |
| Terminal inside the interface | yes | `!` runs a shell | yes | `:shell`, leaving the interface | yes | no | yes |
| Mouse | yes | — | yes | optional | no | yes | yes |
| Simplified Chinese interface | yes | yes | yes | no | no | no | no |
| License | Apache-2.0 | GPL-3.0-or-later | GPL-3.0-or-later | GPL-2.0-or-later | MIT | MIT | GPL-2.0 |

What I use myself:

- Remote, on the command line: [lftp](https://lftp.yar.ru/)
- Remote, in a terminal UI: rse
- Local, in a terminal UI with vi keys: [vifm](https://vifm.info)

## Security Audit

[![review](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Freview.json)](audit/reviews)
[![deny](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fdeny.json)](https://github.com/lutianyu2001/remote-sync-explorer/actions/workflows/audit.yml)
[![vet](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fvet.json)](audit/vet)
[![geiger](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fgeiger.json)](audit/geiger)
[![miri](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fmiri.json)](audit/miri)
[![asan](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fasan.json)](audit/asan)
[![coverage](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fcoverage.json)](audit/coverage)
[![kani](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fkani.json)](audit/kani)
[![fuzz](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Ffuzz.json)](audit/fuzz)

rse handles passwords, ssh logins and the files on remote servers, so its code has been
audited for security. The audit was done by the project's maintainer, not by an
independent third party: it raises confidence in the code but is no guarantee. The audit
is repeated rather than done once: its latest results are committed with the code in
[`audit/`](audit/), and the badges above (with `audit` under the title for them all)
show whether each still holds for the code on main. At each release CI reruns the parts
whose results no longer hold (fuzzing four hours a target, Kani and Miri a few minutes).
[SECURITY.md](SECURITY.md) describes each part and how to run it, and
[SUPPLY_CHAIN.md](SUPPLY_CHAIN.md) the dependencies. The figures below are from the runs
of 2026-11-02.

| Area | What was audited | Extent |
|---|---|---|
| Threat model | Every place where input from outside, or a secret, reaches rse, reviewed by hand, with each decision written down | 24 decisions in SECURITY.md: where passwords go, host keys (also after falling back to rclone's built-in ssh), what a server can make ssh do, options slipped into ssh, pinned host keys, inline keys in a private ssh-agent, `--rcd` over plain http, file permissions, names and text from servers on screen, overwrites, rsync's command line, the machine's own `rm`, `mv` and `cp`, resumed files, the saved queue |
| `unsafe` code | rse forbids `unsafe` except in functions that allow it by name; each file with `unsafe` has a review, done again whenever the file changes | 15 blocks, each a call that has no safe form (into librclone, `setlocale`, `sigaction`, signal-hook-registry, `pre_exec`), each with the reason it is sound; reviewed by ten independent reviewers ([`audit/reviews/`](audit/reviews/)), no undefined behaviour found |
| AddressSanitizer | The integration tests, which call into librclone, built with AddressSanitizer, which detects invalid memory accesses and leaks at run time | 8 test programs, no error (2026-11-09) |
| Dependencies | Sources, licenses, known vulnerabilities, abandoned and yanked crates (cargo-deny); an audit of every crate (cargo-vet); builds offline from checksummed sources | 205 crates audited: audits imported from Mozilla, Google and the Bytecode Alliance, and 194 of our own; no exemptions. Vulnerabilities are looked up again daily |
| Tests | Unit, screen snapshot and integration tests, including ssh logins against a private `sshd` | 268 tests, reaching 93% of the lines and 80% of the branches |
| Miri | The tests of the modules that need no process, socket or network, run under Miri, which detects undefined behaviour | 74 tests in 13 modules |
| Fuzzing | Random input to every reader of untrusted text, checked against the invariants in SECURITY.md | 6 targets (addresses, ssh options, rsync's command line and output, text shown on screen, the config file, passwords), an hour each: from 1.6 to 65 million inputs per target |
| Kani proofs | Properties proved for every input within a bound | Mouse hit-testing never overflows, for all inputs (3 s, 105 MiB); key names are never cut inside a character, up to 7 bytes (75 s, 1008 MiB) |
| Release build | `overflow-checks = true` | An integer overflow stops rse instead of wrapping |

What this does not show:

- Rust rules out memory errors in rse's own code, not logic errors; the review and the
  tests are what look for those.
- 60 of the 128 crates in the default build use `unsafe` code. That code rests on its
  authors and on the audits above, not on rse's tests, Miri or Kani.
- The rclone compiled into rse is Go code, which none of these checks covers but for
  rse's own rc calls in `librse/librclone-rse/`, which `go vet` and `go test` check; Go checks its
  modules against `librse/librclone-rse/go.sum` when it downloads them.
- Kani proves a property only up to its bound, and fuzzing tries samples. Not proved: the
  decoding of obscured passwords, and the readers of addresses, ssh options, connection
  strings and the config file; tests of every short input and fuzzing check them.

## Prerequisites

- Linux, or macOS 13 or newer (Intel or Apple Silicon); Windows is not supported
- Rust ≥1.88
- Go ≥1.26 (required by rclone v1.75), on `PATH` or named by the `GO` environment
  variable
- A C toolchain (`cc`) for cgo; libclang is **not** needed
- Network access to the Go module proxy for the first build
- OpenSSH ≥8.4 for passwords and one-time codes asked through the system `ssh`
  (optional)
- rsync ≥3.1 for transfers with rsync (optional; without it rclone carries them out).
  macOS's own `rsync` is openrsync, which rse does not use: install rsync, for example
  with Homebrew. A server needs only an `rsync` of any kind, openrsync included. A
  transfer between two servers needs none on this machine: one of the servers must have
  rsync ≥3.1, and the other any rsync

## Installation

### From crates.io (Recommended)

1. Install Rust, Go and a C toolchain (see [Prerequisites](#prerequisites)).
2. Install `rse`:

   ```bash
   cargo install --locked rse
   ```

The first build compiles rclone, with rse's own additions from `librse/librclone-rse/`, which takes a
minute or more. The binary is around 90–115 MB because it contains all of rclone. The
build checks `librclone.h` against the hand-written bindings and fails if rclone ever
changes the four exported functions; on glibc, it checks the one libintl function rse
declares the same way.

### From a Release Archive

Each [GitHub release](https://github.com/lutianyu2001/remote-sync-explorer/releases) has
a ready-built archive for Linux on x86_64 and for macOS on Apple silicon, which needs
neither Rust nor Go. Download the one for your system, unpack it and run its
`install.sh`:

```sh
tar xzf rse-<VERSION>-<SYSTEM>.tar.gz
cd rse-<VERSION>-<SYSTEM>
sudo ./install.sh
```

`<VERSION>` and `<SYSTEM>` are as in the archive's name, such as
`rse-0.2.0-linux-x86_64.tar.gz` (only an example). This installs into `/usr/local`:
`rse` in `bin`, the manual in `share/man` where `man rse` finds it, and the README and
licenses in `share/doc/rse`. To install without `sudo`, for yourself alone, give a
directory of your own:

```sh
./install.sh --prefix=$HOME/.local
```

`--bindir`, `--mandir`, `--docdir` and `--libdir` place each part elsewhere, and
`--destdir=<DIR>` stages the whole installation under `<DIR>` for packaging; `--help`
lists them. When the `bin` directory is not on your `PATH`, the script says so. Installing
a newer archive the same way replaces the old one.

The script lists every file it installed in `<PREFIX>/lib/rse/manifest` and leaves an
`uninstall.sh` beside it, which removes them without the archive:

```sh
sudo /usr/local/lib/rse/uninstall.sh
```

(`~/.local/lib/rse/uninstall.sh` after an install into `~/.local`.) The archive's own
`uninstall.sh`, or `./install.sh --uninstall`, takes the same `--prefix` as the install.
Your settings and bookmarks in `~/.config/rse` stay. The script is plain POSIX `sh`.

### Building from Source

```bash
cargo --config net.offline=false vendor --locked --versioned-dirs --sync fuzz/Cargo.toml vendor
cargo build --release --locked
```

Build-time environment variables, for either way of building:

| Variable | Effect |
|----------|--------|
| `RSE_RCLONE_VERSION` | Build against another rclone version (default: the `v1.75.2` that `librse/librclone-rse/go.mod` pins); Go downloads it |
| `RSE_LIBRCLONE_DIR` | Directory with a prebuilt `librclone.a` and `librclone.h`; skips the Go build entirely (offline builds, packaging) |
| `GO` | The Go binary to use |
| `GOTOOLCHAIN` | Passed to Go as is; when unset, rse sets it to `local` so an old Go fails clearly instead of downloading a toolchain |
| `MACOSX_DEPLOYMENT_TARGET` | Oldest macOS the build runs on; `.cargo/config.toml` sets `13.0`, the oldest the embedded Go runtime supports |
| `CC_<target>` / `TARGET_CC` | C compiler cgo uses for the target, e.g. `CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc` |

Note: release binaries include rclone (MIT) and its Go dependencies, and must ship with
their license texts. `scripts/third-party-licenses.sh` collects the license texts of the
Rust and Go dependencies (needs `cargo-about` and `go-licenses`); a build with
`THIRD_PARTY_LICENSES` pointing at its `licenses.txt` embeds them, for `rse --licenses` to
print, and other builds print a note instead. Among them are Go
modules under LGPL-3.0 and MPL-2.0, whose source ships with a release; see
[SUPPLY_CHAIN.md](SUPPLY_CHAIN.md#licenses-in-a-release).

### Cross-Compiling

`GOOS` and `GOARCH` follow cargo's target, so librclone is cross-compiled along with
rse:

```bash
rustup target add aarch64-apple-darwin
cargo build --release --locked --target aarch64-apple-darwin
# → target/aarch64-apple-darwin/release/rse
```

Between macOS architectures nothing else is needed: cgo uses `clang -arch <arch>`. For
another Linux architecture, cgo uses `<arch>-linux-gnu-gcc` (`i686` for x86, and arm's ABI
after it, as in `arm-linux-gnueabihf-gcc`) unless `CC_<target>` says otherwise, and rustc
needs the same compiler as its linker (`CARGO_TARGET_<TRIPLE>_LINKER`). A musl target
takes the [build without Go](#without-go-an-installed-rclone): with rclone embedded, rse cannot
start on musl, since Go's runtime, linked in as a C archive, reads its arguments from those
of its initialiser, which musl does not pass. Two macOS builds can be joined into one
universal binary:

```bash
lipo -create -output rse <x86_64 rse> <arm64 rse>
```

### Without Go: An Installed rclone

This build embeds no rclone. It starts the one on your `PATH`, v1.72 or newer, in the
background, and stops it on exit:

```bash
cargo build --release --locked --no-default-features
```

It resumes stopped files, but does not retry in chunks. With rclone v1.76.1 or newer, two
kinds of source start over instead: a server without rsync, and an address such as
`ftp://me@box/pub`.

### An rclone Already Running

Any build can use an `rclone rcd` you run yourself, here or on another machine:

```bash
rclone rcd --rc-serve --rc-user <user> --rc-pass <password> &
RCLONE_RC_PASS=<password> rse --rcd http://localhost:5572 --rc-user <user>
```

Plain `http://` is accepted only to this machine (`localhost`, `127.0.0.1`, `[::1]`); an
rcd elsewhere needs `https://` (`rclone rcd --rc-cert … --rc-key …`). Only an rcd on this
machine with `--rc-serve` resumes stopped files, and none retries in chunks.

### Manual Page

`rse --man` prints the manual, `man rse`, in the interface language. To put the English
and the Chinese one where `man` finds them, beside the directory `rse` is in
(`~/.cargo/share/man` after `cargo install`):

```bash
man_dir="$(dirname "$(command -v rse)")/../share/man"
mkdir -p "$man_dir/man1" "$man_dir/zh_CN/man1"
rse -c ui.language=en --man > "$man_dir/man1/rse.1"
rse -c ui.language=zh-CN --man > "$man_dir/zh_CN/man1/rse.1"
```

`man rse` then shows the Chinese one in a `zh_CN` locale. A release archive has both in
`man/`.

## Usage

```text
rse [--config <PATH>] [-c <KEY=VALUE>]... [--bookmarks <FILE>] [--rclone-config <PATH>]
     [--ask-password] [--forget-password <LOGIN>] [--rcd <URL> --rc-user <USER> --rc-pass <PASS>]
     [-T] [--version] [--licenses] [--man] [-h] [LEFT] [RIGHT]
```

- `LEFT`
    - Initial location of the left pane, e.g. `~/work`
- `RIGHT`
    - Initial location of the right pane, e.g. `nas:backup`. Given alone, a remote opens
      here instead of on the left
- `--config <PATH>` (default: `~/.config/rse/config.toml`)
    - remote-sync-explorer config file
- `-c`, `--set <KEY=VALUE>`
    - Set a setting for this run, e.g. `ui.show_hidden=true`; may be given more than once
      (see [Configuration](#configuration))
- `--bookmarks <FILE>` (default: `~/.config/rse/bookmarks.toml`)
    - Bookmarks file to use instead of the default one; see [Bookmarks](#bookmarks)
- `--rclone-config <PATH>`
    - rclone config file
- `--ask-password`
    - Ask for the rclone config password before starting
- `--forget-password <LOGIN>`
    - Forget the ssh password remembered for `LOGIN` (`user@host`) and exit
- `--rcd <URL>`
    - Use an `rclone rcd` that is already running
- `--rc-user <USER>`, `--rc-pass <PASS>`
    - User and password for `--rcd`; `RCLONE_RC_USER` and `RCLONE_RC_PASS` are read when
      they are not given, and keep the password out of `ps`
- `-T, --no-terminal`
    - Turn the [terminal](#terminal) off: no shell can be opened, locally or on a server
- `--version`
    - Print the remote-sync-explorer and rclone versions
- `--licenses`
    - Print the licenses of remote-sync-explorer and of the third-party code built into it
- `--man`
    - Print the manual (`man rse`) in the interface language (see
      [Manual Page](#manual-page))
- `-h, --help`
    - Print help. `rse help` prints it too, on purpose: a directory named `help` is opened
      as `./help`

An encrypted rclone config needs its password before rse starts: use
`--ask-password`, or export `RCLONE_CONFIG_PASS` in the shell that starts rse.

### Getting Started

1. Run `rse`. The left pane shows your home directory, the right one your first rclone
   remote (or your home directory again); `rse ~/work sftp://me@box/srv` starts in those
   two places instead.
2. Move with the arrow keys (or `j` and `k`), open a directory with Enter, go up with
   Backspace. Tab switches between the panes.
3. To open a server, press `:` and type its address, such as `sftp://me@box/srv` (see
   [Locations and Addresses](#locations-and-addresses)). To open one of your rclone
   remotes, press F9 (or `g`): a list of the local disk and the remotes in
   `rclone.conf` opens; type to narrow it, and Enter opens the one chosen. Remotes are
   added with `rclone config`; with none, the list says so.
4. Mark entries with Space and press F5 to copy them into the directory the other pane
   shows, or F6 to move them there. With nothing marked, the entry under the cursor is
   copied. The Transfers window shows the progress; Ctrl+T enters it, to cancel or retry
   a job.
5. `?` lists every key, and `man rse` has the whole manual (see
   [Manual Page](#manual-page)). F10 (or `q`) quits.

The screen, from the top: the address row over each pane; the panes, whose last row
shows the filter and the whole name of the entry under the cursor, and for a few
seconds after a refresh (Ctrl+R or ↻) when it ended and what changed; each pane's
[terminal](#terminal) under it (Ctrl+O), while open; Transfers; the key hints, with the
engine a copy between the panes would use (`rsync` or `rclone`) in reverse video at the
right, and rse's version beside it when the window is wide enough; and the message line,
where messages appear for a few seconds (errors longer; jobs just queued that end
meanwhile say how they went) and an input method shows what it is composing.

### Locations and Addresses

A location is a local path (`~/x`, `/abs`, `relative`) or an rclone path (`nas:`,
`nas:backup/2026`, `sftp:/absolute/path`). Remotes are managed with `rclone config` as
usual.

Names are shown as they are: a character that would not show, such as a control
character, a zero-width space or a mark that reorders text, appears as `�`. An entry a server lists under a
name that could lead out of the directory (`..`, or one with `/` in it) is left out,
and the message line says how many were.

With a single location, a remote or server address opens in the right pane and the left
pane shows the directory rse was started in: `rse sftp://me@box` puts the working
directory on the left and `box` on the right. A single local path opens on the left.

A server can also be opened by its address, without a remote in `rclone.conf`:

| Address | Opens |
|---------|-------|
| `sftp://me@box/srv`, or scp's `me@box:/srv` | sftp through the system `ssh` (see [SFTP Through OpenSSH](#sftp-through-openssh)) |
| `ftp://me@box/pub`, `ftps://…` | FTP; `ftps` is implicit TLS on port 990 |
| `smb://me@nas/share/dir` | SMB; the first name is the share |
| `webdav://host/path`, `webdavs://…` | WebDAV over http or https (`dav://`, `davs://` too) |

A port goes after the host (`sftp://me@box:2222/srv`). sftp paths are absolute;
`sftp://me@box/~/docs`, or no path at all, is in the home directory, and scp's
`me@box:docs` means the same. Without a user, FTP logs in as `anonymous`.

When a login needs a password and the address has none, rse asks for it (on the
terminal before starting, for an address given on the command line) and keeps it in
memory until it quits; a failed listing forgets it, so the next attempt asks again.
`ftp://me:secret@box` also works, but leaves the password in your shell history.

Any other rclone backend can be opened with a connection string, such as
`:s3,provider=AWS,env_auth=true:bucket/path`. A value holding `:` or `,` is quoted with
`'` or `"`, as in `:sftp,ssh='ssh -p 2222 me@box':`.

### Address Bar

Above each pane is a row of boxes: the protocol (`sftp://`, `smb://`, `s3://`, …,
or `Local` on the local disk), the [bookmark](#bookmarks) star, the address bar, and one
button: `↻` reloads the pane (a second one, `⇅`, stands left of it while the pane has a
[terminal](#terminal)).
Only the address bar can be focused (its key is `1` or `3`); the boxes beside it light
up with it, and clicking the protocol box does nothing. A path too long for the bar
shows only the current directory after `«`, as Windows Explorer does (`« photos`);
editing shows it in full.

Enter in the focused address bar, `:` in a pane, or clicking the address bar edits the
address: a window opens under the address bar, with an arrow from the bar to it, and the
bar reads `[Revising]` meanwhile (in a terminal too short for that window the bar itself
is edited). An address too long for the field scrolls; a highlighted `<` or `>` at
either end says text is cut off there, as in readline and nano. The button turns into
`>` once the address differs, and goes there (as Enter does; Enter on an unchanged
address reloads). Esc or a click elsewhere cancels. On the local disk the field holds a
whole address, and the protocol box follows what you type: typing `ftp://` moves it
there, Backspace at the start of the field takes it back, and Ctrl+U clears the field
and the protocol. On a remote or a server the field holds only the path (`backup/2026`,
`/srv`, `~/docs` for the login's home on an sftp server; empty for the remote's root),
so editing it never leaves that server; F9 or `g` chooses another remote or the local
disk.

When a server cannot be reached or refuses the login, its pane shows the error and, under
it, the server's host, as `me@box:2222` (the account and the port only where they are
set). Enter or a click on it edits it, and Enter again, or the `>` button, opens the same
path on the new host; unchanged, Enter or the `↻` button tries the same one again. Either
way rse finds out anew whether the system ssh reaches the server and whether rsync can
[carry out the jobs](#which-program-does-what). The host can be changed for a server
opened by address and for `sftp`, `ftp` and `smb` remotes. A remote's new host is not
written to `rclone.conf`: the pane shows the remote with it (`nas,host=box:`), and the
remote's other settings still apply, its password or key included. A remote that sets its
own `ssh` command names the host there, so it has none to change here.

Marked entries are counted in the pane's bottom right corner (`[2 marked]`). Esc, or a
click on blank space in the pane, clears the marks.

### Bookmarks

The star left of the address bar shows whether the pane's address is bookmarked: `★` if
it is, `☆` if not. Clicking it bookmarks the address, or takes the bookmark away. A
bookmark belongs to the pane it was made in, as the address bar does: one made in the
left pane is listed for the left pane.

`b` opens the bookmarks menu (`:bmarks` in [vi mode](#vi-mode)), as does a right click
on a star or holding the button on it. It has two halves, one under each address bar,
and each half lists the bookmarks of the server its pane is on now: on the local disk,
the local ones; on `sftp://me@box`, those made there. The cursor starts in the active
pane's half; Tab, or ← and →, moves it to the other half. Enter or a click opens a
bookmark in that half's pane, Delete or `d` removes it, Esc closes the menu.

Bookmarks are saved at once in `~/.config/rse/bookmarks.toml`, a table for each server
(`local`, a remote such as `nas:`, or a server address with its login such as
`sftp://me@box`) with a `left` and a `right` list of addresses. No password is saved.

```toml
[local]
left = ["/home/sky/projects"]

["sftp://me@box"]
right = ["sftp://me@box/srv/www"]
```

`--bookmarks <FILE>` uses another file in its place, for that run: rse then reads and
saves only `<FILE>` (creating it with the first bookmark) and leaves the default file as
it is, so a set of bookmarks can be kept apart for one project.

### Keys

These are the keys of the default mode; [vi mode](#vi-mode) has vifm's instead. All of
them can be changed in the config file. F keys have letter aliases for keyboards without
them, and, as in Midnight Commander, Alt with a digit stands for one: 1 to 9 for F1 to F9,
0 for F10, q for F11 and w for F12 (Alt with a key the config binds keeps that meaning).
So does Esc followed by the digit within a second, except in vi mode, where a digit
after Esc starts a count; Esc first does what Esc does, and one that closes a dialog
starts no such pair. The mc column gives the key Midnight Commander uses for the same
action, for those who know it; a key the two share spans both columns.

<table>
<thead>
<tr><th>Action</th><th>rse</th><th>mc</th></tr>
</thead>
<tbody>
<tr><td>Switch panes</td><td colspan="2">Tab</td></tr>
<tr><td>Focus a window: left address bar / left pane / right address bar / right pane / Transfers (the key is shown in each window's top left corner; a pane is named Local or Remote after what it shows)</td><td>1 / 2 / 3 / 4 / 5</td><td>—</td></tr>
<tr><td>Move the cursor</td><td>↑ ↓ / j k, PgUp PgDn, Home End</td><td>↑ ↓, PgUp PgDn, Home End</td></tr>
<tr><td>Open directory</td><td>Enter / l</td><td>Enter</td></tr>
<tr><td>Parent directory (the cursor lands on the one you left)</td><td>Backspace / h</td><td>Ctrl+PgUp</td></tr>
<tr><td>Mark and move down</td><td>Space / Insert</td><td>Insert / Ctrl+T</td></tr>
<tr><td>Clear marks; in the address bar, go back to the entries</td><td>Esc</td><td>—</td></tr>
<tr><td>Mark all / unmark all</td><td>a / Ctrl+A</td><td>—</td></tr>
<tr><td>Filter by name, on the pane's last row (Enter keeps it, Esc clears it; the entries still scroll meanwhile)</td><td>/</td><td>—</td></tr>
<tr><td>Sort by name, size, time</td><td>s</td><td>—</td></tr>
<tr><td>Reverse the sort order</td><td>S</td><td>—</td></tr>
<tr><td>Show or hide dot files on this server (<code>hidden_scope</code>: or in both panes)</td><td>.</td><td>Alt+.</td></tr>
<tr><td>Go to a path, remote or address, e.g. <code>nas:backup</code>, <code>ftp://me@box/pub</code></td><td>:</td><td>Alt+C</td></tr>
<tr><td>Choose what the pane shows from a list of the local disk and the remotes in <code>rclone.conf</code> (type to narrow it; with no remotes, it says how to add one)</td><td>F9 / g</td><td>—</td></tr>
<tr><td><a href="#bookmarks">Bookmarks</a> of the server each pane is on</td><td>b</td><td>Ctrl+\</td></tr>
<tr><td>Swap panes</td><td colspan="2">Ctrl+U</td></tr>
<tr><td>Reload the pane</td><td colspan="2">Ctrl+R</td></tr>
<tr><td>Copy to the other pane</td><td>F5 / c</td><td>F5</td></tr>
<tr><td>Move to the other pane</td><td>F6 / m</td><td>F6</td></tr>
<tr><td>Rename the entry under the cursor</td><td>F2 / r</td><td>Shift+F6</td></tr>
<tr><td>New directory</td><td>F7 / n</td><td>F7</td></tr>
<tr><td>Delete</td><td>F8 / Delete</td><td>F8</td></tr>
<tr><td>Overwrite mode on or off: copies, moves and renames replace existing files without asking (off at every start; a red row across the top shows it is on)</td><td>O</td><td>—</td></tr>
<tr><td>Enter or leave the transfer queue, the newest jobs first; there x cancels, r retries a failed job or redoes a done one, R retries in chunks (see <a href="#failures-and-retries">Failures and Retries</a>), c clears finished jobs</td><td>Ctrl+T</td><td>Ctrl+X J</td></tr>
<tr><td>Terminal under the active pane, in its directory, locally or on a server reached through ssh; in the terminal, back to the panes, folding it to five lines; <code>exit</code> in it closes it (see <a href="#terminal">Terminal</a>)</td><td colspan="2">Ctrl+O</td></tr>
<tr><td>Keep the active pane and its terminal in the same directory, or stop: a <code>cd</code> in either moves the other (off at every start; the <code>⇅</code> button is lit while it is on)</td><td>Ctrl+S</td><td>—</td></tr>
<tr><td>Error log (last 100)</td><td>E</td><td>—</td></tr>
<tr><td>Settings page: change the settings of the config file (see <a href="#configuration">Configuration</a>)</td><td>F4</td><td>—</td></tr>
<tr><td>Help</td><td>?</td><td>F1</td></tr>
<tr><td>Quit</td><td>F10 / q</td><td>F10</td></tr>
</tbody>
</table>

Copy and move act on the marked entries, or on the entry under the cursor when nothing
is marked. The target is the other pane's directory.

With a Chinese or Japanese input method on, the punctuation keys still work: `？`, `：`,
`／` (or `、`) and `。` act as `?`, `:`, `/` and `.`.

### Vi Mode

Vi mode gives rse vifm's keys: key sequences such as `dd` and `Ctrl+W x`, counts in
front of a key, `:` commands and `/` search. Turn it on in the settings page (F4, `Keys`),
where it holds at once, or in the config file:

```toml
[ui]
key_mode = "vi"
```

What you type toward a sequence or a count shows on the message line, and Esc drops it,
together with the marks, as in vifm. `:` and `/` open a line in place of the message
line: Enter runs it, Esc or Backspace on an empty line leaves it. The F keys work in vi
mode too, and the bottom row, the help screen (`:help`, F1) and the windows show vi
mode's keys.

<table>
<thead>
<tr><th>Action</th><th>vi mode</th></tr>
</thead>
<tbody>
<tr><td>Switch panes; the left or the right pane</td><td>Tab / Space / Ctrl+W w; Ctrl+W h, Ctrl+W l</td></tr>
<tr><td>Move the cursor; a count first moves that many entries, or to that entry: <code>5j</code>, <code>5G</code>, <code>5gg</code>, <code>:5</code></td><td>j k / ↑ ↓, Ctrl+F Ctrl+B / PgDn PgUp, gg G / Home End</td></tr>
<tr><td>Open directory; parent directory</td><td>l / Enter; h / Backspace</td></tr>
<tr><td>Mark or unmark the entry under the cursor</td><td>t</td></tr>
<tr><td>Mark the entry under the cursor; every entry</td><td>:select; :%select</td></tr>
<tr><td>Drop what is typed toward a key, and the marks</td><td>Esc</td></tr>
<tr><td>Filter by name, as <code>/</code> does in the default mode</td><td>=</td></tr>
<tr><td>Go to the next entry whose name has the text typed, forward or backward (case counts, as by default in vifm; the text is plain text, not a regular expression); the next or the previous match, with a count the third one: <code>3n</code></td><td>/ ?; n N</td></tr>
<tr><td>Sort by name, size, time; reverse the order</td><td>s, :sort; S</td></tr>
<tr><td>Dot files: toggle, show, hide</td><td>za, zo, zm</td></tr>
<tr><td>Go to a directory: from the pane's own (<code>:cd ..</code>, <code>:cd photos</code>), absolute, <code>~/…</code>, <code>remote:path</code> or an address such as <code>sftp://me@box</code>; with nothing after it, home</td><td>:cd</td></tr>
<tr><td>Choose what the pane shows from the local disk and the remotes</td><td>F9</td></tr>
<tr><td><a href="#bookmarks">Bookmarks</a>: the menu; bookmark the pane's address; take it out</td><td>:bmarks; :bmark; :delbmarks</td></tr>
<tr><td>Swap panes</td><td>Ctrl+W x</td></tr>
<tr><td>Reload the pane</td><td>Ctrl+L</td></tr>
<tr><td>Copy, move to the other pane</td><td>:copy, :move (F5, F6)</td></tr>
<tr><td>Rename the entry under the cursor, in a dialog or to the name given</td><td>cw, :rename, :rename NAME (F2)</td></tr>
<tr><td>New directory, in a dialog or of the name given</td><td>:mkdir, :mkdir NAME (F7)</td></tr>
<tr><td>Delete, after you confirm</td><td>dd / DD, :delete (F8, Delete)</td></tr>
<tr><td>Overwrite mode on or off</td><td>O</td></tr>
<tr><td>Enter or leave the transfer queue (its keys are those of the default mode)</td><td>Ctrl+T</td></tr>
<tr><td>Terminal under the active pane; in the terminal, back to the panes</td><td>:shell, F3</td></tr>
<tr><td>Keep the pane and its terminal in the same directory, or stop</td><td>Ctrl+S</td></tr>
<tr><td>Error log; settings page</td><td>E; F4</td></tr>
<tr><td>Help</td><td>:help, F1</td></tr>
<tr><td>Quit</td><td>:quit / :qall / ZZ / ZQ, F10</td></tr>
</tbody>
</table>

A command may be shortened as far as vifm allows: `:co` for `:copy`, `:m` for `:move`,
`:d` for `:delete`, `:sor` for `:sort`, `:sh` for `:shell`, `:h` for `:help`, `:q` for
`:quit`. After Ctrl+W, the second key may be pressed with Ctrl too (`Ctrl+W Ctrl+X`). rse's own keys (F9, O, Ctrl+T, Ctrl+S, E, F3, F4, s, S) are ones vifm leaves
unbound. What vifm does and rse has no counterpart for is left out: visual mode, yanking
and putting (`yy`, `p`), registers, marks (`m`), the tags of bookmarks, undo, tabs, `:cd -`, ranges other than
`:%select`, and `:copy` or `:move` to a path of their own. Where rse does differ, it is
in what an action is in rse: `dd` deletes after a confirmation, permanently, as `DD`
does in vifm, since rse has no trash. `[keys]` in the config file changes the default
mode's keys only.

### Mouse

Mouse support is on by default (`[ui] mouse = true`). Every mouse action also has a key.

| Action | Effect |
|--------|--------|
| Click | Move the cursor there, clear marks, focus that pane |
| Ctrl+click or right click | Mark or unmark, keep the other marks |
| Alt+click or Shift+click | Mark everything from the cursor to there, keep the other marks |
| Double click | Open a directory; on `..` go up; copy a file to the other pane, asking only when it has one of that name |
| Wheel | Scroll the pane under the pointer (focus and cursor do not move) |
| Wheel over the transfers, the remote picker or the settings | Move the cursor the way the content of a pane moves: up when a pane would scroll down |
| Drag the scrollbar's thumb / click its track | Scroll that pane: the thumb follows the pointer / jumps there (focus, cursor and marks do not change) |
| Click ▴ / ▾ at the scrollbar's ends | Scroll that pane up / down one row |
| Click a column header (Name, Size, Modified) | Sort by it; again, the other way round |
| Click blank space in a pane | Clear marks, focus that pane |
| Click the address bar | Edit the address |
| Click the ☆ / ★ left of the address | Bookmark the address / take the bookmark away |
| Right click it, or hold the button on it | Open the bookmarks menu, in that pane's half |
| Click the ↻ / > button right of the address | Reload that pane / go to the edited address |
| Click the host under the error of a server that cannot be reached / the ↻ / > button beside it | Edit the host / try again, or go to the edited host |
| Click the ⇅ button left of it (there while the pane has a terminal) | Keep the pane and its terminal in the same directory, or stop; the keys stay where they are |
| Drag | Copy or move (see below) |
| Click a queue row / its ✕ | Select the job / cancel it |
| Double click a queue row / the *(more)* under its redos | Show or hide the job's details: when it was queued and ended, and its last three redos / show or hide its older redos (*(less)*) |
| Click a key hint at the bottom | Run it |
| Click the terminal / wheel over it | Give it the keys / scroll back through its output |
| Drag over a terminal's text | Copy it, through the terminal rse runs in (OSC 52) |

A pane whose entries do not all fit has a scrollbar, in the column inside its right border.

Dragging: press on an entry and move. If that entry is marked, all marked entries are
dragged, otherwise only it. Drop on a directory to put the entries inside it, anywhere
else in a pane to put them in that pane's directory. Dragging near the top or bottom
edge scrolls. Esc cancels. On release a menu offers *Copy*, *Move* and *Cancel*;
afterwards the same conflict checks and confirmations as F5/F6 apply. Set
`drop_action = "copy"` to copy without the menu.

Note: while mouse support is on, hold Shift to select text in most terminals. In tmux
use `set -g mouse on`. On macOS some terminals turn Ctrl+click into a right click (which
also marks) or open their own menu; `multi_select_modifier = "alt"` switches to
Alt+click, and Ctrl+click then marks the range. Most terminals keep Shift+click to themselves,
for selecting text; where one passes it on, it marks the range too.

### Terminal

Ctrl+O opens a terminal under the active pane, across the bottom of its half of the
screen, so each pane can have its own beside the other's; Ctrl+U (swap) takes each
terminal along with its pane. It is your login shell on the local
disk, or on a server reached through the system ssh (see
[SFTP Through OpenSSH](#sftp-through-openssh)) through the master connection rse already
holds, so there is no second login. Other remotes have no terminal. It starts in the
directory the pane shows, on a clean screen: what a server prints before the shell (a
banner, the message of the day) is wiped, and bash, zsh and fish get Ctrl+L as their
first input, which clears what their startup files print.

While the terminal has the keys (its border is green), every key goes to the shell,
Ctrl+C and Esc included. Ctrl+O gives the keys back to the panes, and from there to the
active pane's terminal again; the terminal stays open meanwhile, folded to the last five
lines up to its cursor (its shell keeps the full size). A click on a terminal gives it
the keys, unfolded, and makes its pane the active one.

A pane and its terminal each go their own way until you tie them together: Ctrl+S in the
panes, or a click on the `⇅` button that stands left of `↻` while the pane has a terminal,
turns that on for the pane, and again off; the button is lit (reverse video) while it is
on, and it is off at every start. Turned on, the terminal first goes to the pane's
directory. From then on, when the pane goes
to another directory there (on the same disk or server), the terminal follows: rse types
a `cd` into the shell, after clearing a half-typed line, with a leading space that keeps
it out of the history of most shells. While a command runs in the shell (rse asks with
`ps`), the `cd` waits and is typed once the command ends, so it never lands in a program
such as `vim`. A directory whose name holds a control character is not followed.

The pane follows the terminal too, while the two are tied: after a line typed into the
terminal, once the shell is back at
its prompt, rse asks where the shell is (`/proc/<pid>/cwd`, or `lsof` where there is no
`/proc`, through the same connection) and, when that changed, the pane goes there, so a
`cd` in the terminal moves the file list with it. The keys stay with the terminal. A
directory the pane cannot show (outside the root of the remote it was opened on) leaves
the pane where it is. Left untied, the shell is never asked.

No key
of rse closes the terminal, since any key it took would be lost to the programs in it:
it closes when its shell ends, with `exit`. The wheel scrolls back through its output. If a program
you run needs Ctrl+O, bind the terminal to another key (`terminal = [...]` under
`[keys]`). `-T` (`--no-terminal`) turns the terminal off for the session, locally and on
servers, for when no shell should be opened from rse.

### Conflicts, Moves and Cancel

- When you confirm an operation, rse lists its source again before queuing anything.
  Entries the pane still shows but that have gone from the source (deleted or renamed
  by something else) are named in a dialog, and the pane lists the directory again:
  *Skip them* goes on with the others, *Cancel* queues nothing, and when none is left
  the dialog only says which have gone. A rename whose entry has gone is not attempted.
- Each job lists its source again as it starts and after it fails, as the entry may go
  while the job waits or runs. A job whose entry has gone shows as failed in the queue
  and in the error log, is not tried again, and a dialog asks about it: skip, skip all
  the jobs whose source has gone, or keep failed, which leaves this job and those not
  yet decided failed (retrying one checks its source again).
- When the target already has an entry with the same name, rse asks: overwrite, skip,
  overwrite all, skip all or cancel. Skip is the default, and names that differ only in
  case count as the same (many targets, such as macOS disks and cloud drives, do not
  tell them apart). The target is listed again for this check, even when a pane shows
  it, so a file that appeared there since is not overwritten without asking.
- Each job lists its target again as it starts and when it is retried, so a file that
  arrived while the job waited is not overwritten either. A listing cannot see a
  transfer in flight, so a job also waits while another that writes, moves or deletes
  an entry of its name (in any case) in the same directory is under way or queued
  before it: two jobs never write one file at once, and the later one sees what the
  earlier wrote. A job that finds its name taken does not start: it shows as failed in
  the queue and in the error log, and a dialog asks about it, with overwrite, skip, the
  same for all the jobs waiting on a conflict, and cancel, which leaves every job not
  yet decided failed (retrying one checks again). Items you chose to overwrite when the
  operation was queued are not asked about again. A file that something else puts in
  the target between the last check and the start of the transfer is still overwritten.
- A rename checks the new name against the server, not only against the pane, and is
  refused when another entry has it (in any case).
- Overwrite mode (`O`) leaves these checks out: copies, moves and renames replace what
  the target has without asking, though jobs still wait for one another as above. It is
  off at every start; while it is on, a red row across the top of the screen says so,
  and the copy and move confirmations repeat it.
- Overwriting goes on where it can: identical files are skipped (by size and
  modification time, or by checksum with `checksum = true`), a file a stopped transfer
  left half done is resumed, and different files are replaced. Copying a directory
  merges it into an existing one this way.
- Between the local disk and sftp servers, a copy or move gives what it writes the
  source's permissions less the target's umask, as `cp` does, and a file it replaces
  keeps its own. Tick *Keep permissions* (Space, or a click) in the confirmation or
  conflict dialog, or choose *Copy (with permissions)* or *Move (with permissions)*
  after a drop, to give them the source's own instead, as `cp -p` does;
  `keep_permissions = true` ticks the box from the start. Other remotes, and sftp
  through rclone's built-in ssh, keep the target's defaults, and offer neither.
- A move across remotes is a copy followed by deleting the source. If it is cancelled
  midway, the files copied so far are already gone from the source. After a directory
  move rse removes the emptied source directory.
- Cancelling or pausing a transfer keeps what it has done of the file under way, so that
  a retry goes on from there: rclone keeps it as `<name>.rse-partial` beside the target,
  rsync in a `.rse-partial/` directory there. They are never copied by rse, nor are your
  own files and directories of those names; delete them if you give the transfer up. A
  target that cannot resume (S3 and other cloud storage, or sftp through rclone's
  built-in ssh) is left without a partial file.
- A copy inside a server that has no rsync for it, by the server's own `cp`, shows no
  progress and is made under the name `.rse-copy.<number>`
  beside its target and renamed once it is whole, so the target never holds half a copy.
  Cancelled, paused or failed, it is removed, and a retry starts over. It copies links as
  links, keeps times, and gives permissions as above.
- Files copied within one volume that can clone them (APFS on macOS, btrfs or XFS on
  Linux) are cloned instead of copied byte by byte, so such copies finish at once.

### Failures and Retries

- A job that fails is tried again by itself: after `retry_delay` seconds, up to
  `retries` times, each wait twice the one before with `retry_backoff` (at most five
  minutes). While it waits it shows in yellow with the time left, `x` cancels it and `r`
  runs it at once; each retry goes into the error log (`E`). A target that already has
  the job's name is not retried: that is a conflict, asked about as above. Nor is a job
  whose entry has gone from its source, which is asked about as above. A failure of the
  check of the source or the target, such as a listing that times out, is retried like
  any other, the job keeping the error it failed with.
- A job that has failed every retry shows in red, the count of failures at the top of the
  Transfers window is red, and so is the window's frame while it is not focused. A dialog
  lists the jobs that failed, each with its error, and asks what to do:
  - **Retry now** runs them again at once. Where the target resumes a stopped file (the
    local disk, an sftp server through the system ssh, rsync), the retry goes on from the
    partial file.
  - **Retry in chunks** sends each file larger than `chunk_size` MiB in chunks, each
    chunk sent again by itself when it fails (as many times as `retries` says, waiting as
    for a job), and the target puts the file together once all have arrived. It is
    offered when one of the jobs is carried out by rclone onto a target that can do this:
    object storage with multipart uploads (S3 and its kin, B2, Azure Blob, Oracle Object
    Storage), which cuts the file at its remote's own `chunk_size` in `rclone.conf` (5 MiB
    on S3, more for a file that would need over 10,000 chunks), and SMB and Azure Files,
    which are written at each chunk's place, in chunks of `chunk_size`. The others in the
    dialog are retried as they are. A chunked copy that fails gives up the chunks it sent,
    so the target never holds part of a file.
  - **Later** (or Esc) leaves them failed in the Transfers window, where `r` retries the
    job under the cursor and `R` retries it in chunks.
- Jobs that fail while the dialog is open join it. With `chunked_retry = true`, the
  automatic retries of a job whose target takes chunks go in chunks too.

### Slow and Silent Servers

- While a directory loads, `..` stays at the top: go back up without waiting.
- A directory listed earlier in the session shows that listing at once, with its time
  under it, and is refreshed in the background; the rows stay put while entries are
  marked, dragged, or in a dialog, and refresh once you are done. If the refresh fails,
  the earlier listing stays; Ctrl+R shows the error.
- A listing gives up after 15 s without a connection or 60 s without data; past 5 s the
  pane says how long it has waited.
- When an sftp server stops answering, the panes on it say so: `no answer, retry 2/3,
  9 s left` counts ssh's keepalives until it gives up.

## Which Program Does What

sftp, and rclone working through it, have two slow habits that this routing is there to
avoid:

- **A round trip per file**: rclone deletes, and compares before a merge, with a request
  per file that waits for the server's answer (a few at once, one per connection), so a
  tree of many small files takes about as many round trips as it has files.
- **Downloading and uploading again**: sftp has no copy, so rclone copies a file inside
  one server by downloading it to this machine and uploading it back.

Between two servers rclone has the first habit too: every file is a download and an
upload of its own. There rse joins the two servers' rsyncs instead: one of them starts
the transfer, with `cat` as its remote shell, and what it writes reaches the other
server's `rsync --server` through this machine, and back. The data still passes through
this machine, as one stream for the whole job, and the servers need no way to reach
each other. The target's rsync fetches when it is 3.1 or newer; otherwise the source's
sends. The other rsync is given only the few options every rsync knows, so it may be
openrsync, the `rsync` of macOS, or an rsync older than 3.1. The local disk and a server
with such an rsync are joined the same way, the local rsync starting the transfer.

So wherever the machine that holds the files can do the job itself, it does: one command
(`rm -rf`, `mv`, `cp`, its own rsync) instead of a request per file, and the data never
leaves the server. Every job goes to the first program in this table that can carry it
out. "A server"
means an sftp server reached through the system ssh (see
[SFTP Through OpenSSH](#sftp-through-openssh)); rse asks it once whether it has `sh`
and an rsync it can use. "A free name" is a target nothing is at yet; a move onto what
is there, or one in overwrite mode, merges instead.

| Job | Where | Carried out by |
|---|---|---|
| Copy, move | Between the local disk and a server with rsync 3.1 or newer, when the local rsync is 3.1 or newer too | rsync, through the server's login |
| Copy, move | Between the local disk and a server with `sh` and another rsync (openrsync on macOS, an rsync older than 3.1), when the local rsync is 3.1 or newer | The local rsync, talking to the server's through the server's login |
| Copy, move | Between two servers that both have `sh` and rsync, one of them rsync 3.1 or newer | That server's rsync, talking to the other's through this machine |
| Copy | Inside a server with rsync 3.1 or newer | The server's rsync; nothing leaves the server |
| Move onto what is there | Inside a server with rsync 3.1 or newer | The server's rsync |
| Delete | On the local disk, or a server with `sh` | The machine's `rm -rf`, one command |
| Move to a free name | Inside the local disk, or inside a server with `sh` | The machine's `mv`, one command |
| Copy to a free name | Inside a server with `sh` but no usable rsync | The server's `cp`, without progress |
| Copy, move onto what is there | Inside a server with `sh` but no usable rsync | rclone, comparing file by file; each file it copies is copied by the server's `cp` |
| Delete | On a server without `sh` (an sftp-only account) | rse's own sftp, up to 64 requests under way at once |
| Rename, new directory | Anywhere | rclone, one request: on the local disk and on any sftp server, one rename or one mkdir there, whatever the size of the directory |
| Anything else | Copies inside the local disk, other remotes, two servers of which one has no rsync or neither has rsync 3.1 or newer, servers on rclone's built-in ssh, a server without `sh` (except deletes) | rclone |

With `engine = "rclone"` under `[jobs]`, rclone carries out every job, and the
machine's `rm`, `mv` and `cp` and rse's own sftp are never used. The bottom row of the
screen names the program that copies between the two panes; the name flashes three times
when it changes.

How a server is logged in to decides which rows can apply: one reached through rclone's
built-in ssh is "Anything else" for every job, so a copy inside it is downloaded and
uploaded again and a delete is one round trip per file. rse uses the system ssh for an
sftp server unless [one of the reasons for falling back](#fallback-to-rclones-built-in-ssh)
applies.

## Configuration

Each setting is taken from the highest of these layers that has it:

```text
the defaults  <  your config.toml  <  the environment (RSE_...)  <  --set on the command line
```

- **Your file**: `~/.config/rse/config.toml` (or `$XDG_CONFIG_HOME/rse/config.toml`, or
  `--config <PATH>`). It is optional and needs only the settings you change. Unknown
  settings and values of the wrong type are errors that give the file, line and column,
  so typos do not go unnoticed.
- **The environment**: `RSE_` and the key upper-cased, dots made underscores, e.g.
  `RSE_JOBS_MAX_CONCURRENT=4` or `RSE_UI_MOUSE=false`; a list is comma-separated:
  `RSE_KEYS_COPY=F5,c`.
- **The command line**: `--set KEY=VALUE` (or `-c`), as many as needed, for this run
  only: `rse -c ui.show_hidden=true -c jobs.engine=rclone`.

A value of the environment or the command line that does not fit its setting is an
error that names the variable or says it is the command line's.

The settings page (F4) lists every setting, `[keys]` included, with the value your file
gives it, and changes it there. A setting that is on or off or has a few values stands
between two arrows: Left and Right, or a click on an arrow, take the value before and
the next one (so does Space), and Enter, or a click on the setting, opens the list of
its values to choose from. Enter or a click edits the other settings, keys as their
names with spaces between them (`F5 c`). Del takes a setting
out of the file, which leaves its default. A change is written to your file at once, and
the rest of the file, comments included, stays as you wrote it; a value that does not fit
its setting is not written. `ui.show_hidden`, `ui.hidden_scope`, `ui.mouse`,
`ui.multi_select_modifier`, `ui.drop_action`, `ui.language`, `ui.key_mode`,
`jobs.max_concurrent`, the retry settings (`jobs.retries`, `jobs.retry_delay`,
`jobs.retry_backoff`, `jobs.chunked_retry`, `jobs.chunk_size`) and the keys hold at
once, the other settings from the next start. Where the environment or `--set` sets a
setting for this run, the page shows that value beside the file's.

The settings and their defaults, as [`src/defaults.toml`](src/defaults.toml) has them,
with `[keys]` (every action's defaults are on the help screen, `?`):

```toml
[rclone]
config = ""                     # rclone.conf path; empty = rclone's default
transfers = 4                   # rclone --transfers
checkers = 8                    # rclone --checkers
browse_threads = 2              # threads for listings and other short calls
system_ssh = true               # sftp through the system ssh, one login per server

[ui]
left = "~"                      # left pane at start
right = ""                      # right pane at start; empty = first remote's root
show_hidden = false
hidden_scope = "server"         # what the key for dot files acts on; or "both" panes
mouse = true
multi_select_modifier = "ctrl"  # or "alt"
drop_action = "ask"             # or "copy": copy on release without the menu
language = "auto"               # "en", "zh-CN", or "auto": Chinese for a zh* locale
key_mode = "default"            # or "vi": vifm's keys; [keys] is for the default mode

[jobs]
max_concurrent = 2              # jobs running at once; the rest wait
poll_ms = 500                   # progress refresh
engine = "auto"                 # or "rclone": never rsync, nor the machine's rm, mv and cp
checksum = false                # tell files apart by checksum, not size and time
keep_permissions = false        # copies keep the source's permissions (the dialogs' first choice)
retries = 3                     # a failed job is tried again by itself this many times
retry_delay = 5                 # seconds before the first retry
retry_backoff = true            # each further retry waits twice as long, up to 5 minutes
chunked_retry = false           # retries send files in chunks the target puts together
chunk_size = 64                 # chunked: files larger than this many MiB, in such chunks

[keys]
copy = ["F5", "c"]
move = ["F6", "m"]
# Any action from the help screen (?) by its name: switch_pane, up, down,
# page_up, page_down, home, end, enter, parent, mark, mark_all, filter, sort,
# sort_reverse, toggle_hidden, goto, remote, swap, refresh, copy, move, rename,
# mkdir, delete, overwrite_mode, queue, terminal, terminal_sync,
# focus_left_address, focus_left, focus_right_address, focus_right,
# focus_queue, error_log, settings, help, quit, queue_cancel, queue_retry,
# queue_retry_chunked, queue_clear.
# Keys are written like F5, c, E, Ctrl+U, Alt+x, Space, Enter, PgDn, Delete.
```

rclone's own log messages go to `~/.cache/rse/rclone.log` (`~/Library/Caches/rse/` on
macOS) while the interface is open. Unfinished jobs are saved in
`~/.local/state/rse/queue.json` (or `$XDG_STATE_HOME/rse/queue.json`), readable by you
alone; a server opened by address is saved without its password, which it gets back
when you open the server again.

## Languages

rse speaks English or Simplified Chinese: `language` in `[ui]` picks one, and `auto`
(the default) follows the system locale, as gettext does (`LANGUAGE`, `LC_ALL`,
`LC_MESSAGES`, `LANG`), on macOS too; with none of them set, the system's language
(on macOS, the one in System Settings). This covers the interface, `rse --help` and its errors, and the
errors and prompts at start-up; the setting already applies to `--help`.
System errors such as "No such file or directory" follow it too when glibc has the
translations (Linux). What rclone, ssh and the reader of the settings say stays in
English, and so does the log file.

The manual, `man rse`, is in both languages too (see [Manual Page](#manual-page)).

The texts live in [Fluent](https://projectfluent.org) files, `locales/en/rse.ftl` and
`locales/zh-CN/rse.ftl`, built into the binary.

## SFTP Through OpenSSH

rse reaches sftp servers through the system `ssh` by default, so everything in
`~/.ssh/config` applies (host aliases, ProxyJump, keys, …). Before the first use of a
server it logs in once and keeps that OpenSSH master connection open; all the
connections rclone makes go through it. A server therefore sees one login per session,
not one for each of rclone's parallel connections, which keeps tools such as fail2ban
from banning you. rse's connections send a keepalive after 15 s of silence and give up
after 3 unanswered, unless `~/.ssh/config` sets `ServerAliveInterval`. The connection is shared by every remote or address for the same
account on the same server, closes when rse quits, and otherwise ends 15 minutes after
its last use; a master set up by your own `ControlMaster`, `ControlPath` and
`ControlPersist` lasts as `ControlPersist` says, also after rse quits. Remotes reaching one account with different settings, such as their own
`known_hosts_file`, get connections of their own. Whatever `~/.ssh/config` says, these
connections forward no agent, X11 or ports and run no local or remote command, as
OpenSSH's own sftp does; the [terminal](#terminal) alone runs a command on the server,
your login shell, and forwards nothing either.

This covers `sftp://` and `me@box:` addresses, `:sftp,…` connection strings, and sftp
remotes in `rclone.conf`. An sftp remote reached through another remote (a `crypt`,
`alias` or `union` over it, for example) is opened by rclone itself, as rclone always
does, with its built-in ssh; to have it use OpenSSH there too, give that sftp remote an
`ssh = …` line of its own. A remote's `host`, `user`,
`port`, `key_file`, `pubkey_file` and `known_hosts_file` become ssh options, and so do
the algorithms it names (`ciphers`, `key_exchange`, `macs`, `host_key_algorithms`). A remote
with its own `ssh = …` line is left as it is. A `host` or `user` that starts with `-`
uses rclone's built-in ssh, since the system `ssh` would read it as an option. So does
a remote with options only the built-in ssh honours, such as `use_insecure_cipher` or a
proxy, still checking host keys against `known_hosts` as ssh would. A key kept in
`rclone.conf` itself (`key_pem`) goes into an `ssh-agent` of rse's own, from memory and
never into a file, which only that remote's ssh uses and which ends with rse; a
passphrase for it is asked for as a key file's is. A certificate kept there (`pubkey`)
is given to ssh in a file of the session's. Pinned host keys (`host_keys`) are checked
by ssh against those keys alone, without a question, and a server showing another is
refused; with `pin_host_key`, a server's key for an algorithm with none pinned is asked
about as a new server's, and once accepted is added to the remote's `host_keys` in
`rclone.conf`, as rclone does (for a connection string, for the session only). As in
rclone, a remote with a `known_hosts_file` ignores its pins. A
`known_hosts_file` of the remote's own is the file ssh checks; a server not in it is
asked about as below, where rclone itself would refuse it.

Logging in can need a password, a key passphrase or a one-time code. A password
(`pass`) or key passphrase (`key_file_pass`) kept in `rclone.conf` is given to ssh
without asking; a password or passphrase it lacks is asked in a dialog, such as
`me@box's password:`, and anything else in the login's terminal (below). A `pass` or `key_file_pass` not made by `rclone obscure` (written in
plain text, say) is not used: rse asks for it instead, and a window under the dialog
says why, as it does when the server refuses the `pass` or the `key_file_pass` does not
unlock the key. This needs OpenSSH 8.4 or newer (`ssh -V`); with an older one,
remotes that need a password use rclone's built-in ssh. The password and
passphrase from `rclone.conf`, and a remembered password, only answer ssh's own question
for that account or for the remote's `key_file`: a jump host's question, or a server
asking for a key passphrase, is put to you, and what you type there is not remembered.
A login that makes no progress for two minutes, not counting the time you take to
answer, is given up.

### Remembered Passwords

The password dialog has a **Remember password** box (Tab or a click toggles it). When it
is ticked and the login succeeds, rse keeps the password in `~/.ssh/rse-passwords` and
gives it to ssh the next time that account logs in, after any password in
`rclone.conf`. The file has one line per account:

```text
me@box.example.com 3T9PgUymd9w-jZk2CoHnCElf
root@10.0.0.5:2222 dlGK7HGgNL9oJ5cxgg8FeI5Ne_Yjjg
```

The account is written as ssh resolves it (`ssh -G`): the real user and host name
rather than a host alias, with `:port` when it is not 22. The password is obscured the
way `rclone.conf` keeps passwords: `rclone reveal` shows it, and a value made with
`rclone obscure` can be written in by hand. Obscuring only keeps a password from being
read at a glance, so, as ssh does with private keys, rse uses the file only while it is
readable by you alone (`chmod 600`). Other lines, such as `#` comments, are left alone.

When rse asks for a password although one was remembered, a window under the dialog
says why: ssh refused the remembered password, the file cannot be used (for example
because others can read it), or saving the password failed last time. When ssh asks
again for another reason, the window shows what ssh said, such as
`ssh: Permission denied, please try again.` A new password remembered then replaces a
refused one, and one not remembered removes it. To forget a password, delete its line,
or run:

```bash
rse --forget-password <user>@<host>
```

These problems also go to the rclone log.

### The Login's Terminal

Other questions, such as a one-time code, a link to sign in at or a new host key, open a
terminal for the login. Answer there as in any terminal; it closes once the login is over.

Esc or Ctrl+C gives the login up.

A login script can answer instead of you. Give one per server in your config:

```toml
[login_scripts]
"<HOST>" = "<COMMAND>"
```

`<HOST>` is the server as the remote or address names it, or its `HostName` in
`~/.ssh/config`. rse runs `<COMMAND>` with `sh` for each of ssh's questions but host keys:

| The script gets | The script gives |
|-----------------|------------------|
| the question as its last argument | the answer as the first line of its output; an empty line is Enter |
| `RSE_LOGIN_HOST`: the `<HOST>` it was given for | exit status 0; anything else, or no end within 2 minutes, means no answer |
| no input | on failure, a last line on stderr, which the terminal shows |

This is how ssh runs an `SSH_ASKPASS` program, so such a program works as it is. When a
script fails, or the server asks the same question again after its answer, the rest of
that login is asked of you.

### Fallback to rclone's Built-in SSH

rclone's built-in ssh is used instead (logging in once per connection, with rclone's own
settings) when:

- there is no `ssh` program, or `system_ssh = false` is set under `[rclone]` in rse's
  config;
- the remote needs something only the built-in ssh can do: a proxy or
  `use_insecure_cipher`, or an inline key (`key_pem`) when there is no `ssh-agent`;
- logging in through the system ssh fails, for example with a refused key. The built-in
  ssh then checks the host key against ssh's `known_hosts` file (unless the remote sets
  `known_hosts_file`), so a server ssh has never accepted is refused rather than
  trusted. With `StrictHostKeyChecking no` or `accept-new` in your ssh config, a new
  server is let in as OpenSSH would; one listed in any file ssh reads, under any name
  ssh knows it by, must show the key listed there. A changed key is refused, where
  OpenSSH with `no` would go on with password logins turned off. When rse cannot tell
  (a `%` token in the file's path, a `KnownHostsCommand`), it checks.

A server on the built-in ssh stays on it until rse is quit, except one that could not be
reached that way either: trying it again (Ctrl+R, `↻`, or opening it again) tries the
system ssh first.

The reason is written to the rclone log. Two failures are errors instead of reasons to
fall back: a host key that differs from the known one (the built-in ssh does not check
host keys), and a cancelled question (the built-in ssh would only fail again). A server
not seen before is shown with its key's fingerprint and added to `known_hosts` only if
you type `yes`; a `StrictHostKeyChecking` in your ssh config applies
as set. If your ssh config already sets up `ControlMaster` and
`ControlPath`, rse uses those; otherwise its sockets go in `$XDG_RUNTIME_DIR/rse`,
where no other user can create anything, or in `/tmp/rse-<uid>` on systems without
it, such as macOS. When that directory cannot be used, for example because another user
created it first, sftp uses rclone's built-in ssh as above, still checking host keys,
and rse shows why on startup. None of this applies with `--rcd`: that rclone runs on
its own machine.

## Testing

```bash
cargo test --workspace           # unit, snapshot and integration tests
cargo clippy --workspace --all-targets   # pedantic, unwrap_used and expect_used are errors
cargo fmt --all --check
(cd librse/librclone-rse && go vet ./... && go test ./...)   # rse's own rc calls, built into librclone
```

- Unit tests drive the interface logic with a fake backend; screen snapshots are kept
  with [insta](https://insta.rs) (`cargo insta review` after an intended change).
- Screen snapshots are taken in English; a few are repeated in Chinese to check that
  wide characters line up.
- How parts of rse work, and why: [docs/design/](docs/design/).
- How fast copies are, and how that was measured: [docs/performance.md](docs/performance.md).
- Integration tests run the embedded rclone on the local and memory backends, cancel
  transfers midway, and browse an sftp remote through a private `sshd` (skipped when
  `sshd` is not installed).
- `librse/tests/copy.rs` stops copies midway and checks that the next one resumes, onto
  the local disk and an sftp server; `tests/resume.rs` does so through the system ssh
  and a private `sshd`.
- `tests/rsync.rs` copies and moves with rsync both ways through a private `sshd`,
  and between two of them with either server's rsync starting the transfer, stops
  transfers midway and checks that the next run sends only what was missing
  (skipped when `sshd` or rsync ≥3.1 is not installed).
- `tests/concurrency.rs` checks that rclone calls do not block each other.
- `cargo test` also checks that both language files define the same messages and that
  every message is used.

The window frames, the arrow between windows, the scrolling text field and the lists of
the settings page come from
[lazyui-ratatui](https://github.com/lutianyu2001/lazyui-ratatui).

## Compatibility

Tested on:

- Ubuntu 24.04.4 LTS (x86_64)
  - Rust 1.99.1
  - Go 1.27.3
  - [rclone](https://rclone.org) v1.75.2
  - [OpenSSH](https://www.openssh.com) 9.6p1
- macOS 15.7.9 (Sequoia) on Apple Silicon

## Disclaimer

This project is not affiliated with, endorsed by, or sponsored by rclone or its maintainers. "rclone" refers to the software developed by Nick Craig-Wood (https://github.com/rclone/rclone) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by rsync or its maintainers. "rsync" refers to the software developed by the rsync project (https://github.com/RsyncProject/rsync) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by lftp or its maintainers. "lftp" refers to the software developed by Alexander V. Lukyanov (https://github.com/lavv17/lftp) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by vifm or its maintainers. "vifm" refers to the software developed by the vifm project (https://github.com/vifm/vifm) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by Midnight Commander or its maintainers. "Midnight Commander" refers to the software developed by the Midnight Commander project (https://github.com/MidnightCommander/mc) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by termscp or its maintainers. "termscp" refers to the software developed by the termscp project (https://github.com/veeso/termscp) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by yazi or its maintainers. "yazi" refers to the software developed by the yazi project (https://github.com/sxyazi/yazi) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by far2l or its maintainers. "far2l" refers to the software developed by the far2l project (https://github.com/elfmz/far2l) and is referenced here solely for descriptive purposes.

## License

Copyright 2026 Tianyu (Sky) Lu

The entire repository is licensed under the Apache License, Version 2.0 
(the "License"); you may not use any file in this repository except in 
compliance with the License. You may obtain a copy of the License at

```plaintext
http://www.apache.org/licenses/LICENSE-2.0
```

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License.

## Author

Tianyu (Sky) Lu
