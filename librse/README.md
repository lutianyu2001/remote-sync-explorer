# librse

<p align="right">
    <strong>English</strong> | <a href="./README/README_CN.md">中文</a>
</p>

[![License](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](https://opensource.org/licenses/Apache-2.0)<br>
[![CI](https://github.com/lutianyu2001/remote-sync-explorer/actions/workflows/ci.yml/badge.svg)](https://github.com/lutianyu2001/remote-sync-explorer/actions/workflows/ci.yml)

Library of remote sync engine (librse) copies, moves and deletes files on servers and
cloud storage: with [rsync](https://rsync.samba.org) through the system `ssh` where a
server has it, and with [rclone](https://rclone.org), built in or installed, everywhere else.

The terminal file manager [rse](https://github.com/lutianyu2001/remote-sync-explorer) transfers with it.

## Table of Contents

- [Features](#features)
- [Prerequisites](#prerequisites)
- [Installation](#installation)
- [Usage](#usage)
- [Performance](#performance)
- [Testing](#testing)
- [Compatibility](#compatibility)
- [Disclaimer](#disclaimer)
- [License](#license)

## Features

- Copies and moves between the local disk and a server, sending only what changed
- Goes on from where an interrupted transfer stopped: with rsync, and without it from any
  storage rclone reads onto the local disk or an sftp server
- Downloads a large file over up to 4 connections at once
- Reports a job's bytes, speed, time left and the file under way
- Copies and moves between two servers through this machine
- Deletes, moves and copies inside a server with one command of the server's own
- Removes a directory over sftp alone, 64 requests at a time, on a server that runs no command
- Stops the work on the server when a transfer is stopped here
- Takes any file name, whatever the server's login shell
- Hands everything else to rclone, built in or installed: every storage rclone knows

## Prerequisites

- Linux or macOS
- Rust ≥1.88
- OpenSSH's `ssh`
- rsync ≥3.1, here and on the server
- Go and a C toolchain to build rclone in, or rclone ≥1.72 installed

## Installation

```bash
cargo add librse
```

The feature `librclone`, on by default, builds rclone in, which takes a minute or more the
first time. Without it librse needs no Go, and uses the rclone installed on the machine:

```bash
cargo add librse --no-default-features
```

`rclone::Rcd::start` runs it in the background until the program ends, and tells when it is
missing or too old. `rclone::Http` calls an `rclone rcd` that is already running. Only the
built-in rclone sends files in chunks. From rclone v1.76.1 on, an external one resumes copies
only from local paths and from remotes in its config, named without options.

## Usage

Copy `<LOCAL_DIR>/<NAME>` to `<REMOTE_DIR>/<NAME>` on a server, printing how far it is:

```rust
use std::error::Error;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use librse::rsync::RsyncRemote;
use librse::shell::ShellTarget;
use librse::transfer::{Engines, Kind, Place, Reach, Transfer};

/// The one server of this example, whatever name a place gives it.
struct Server(Vec<String>);

impl Reach for Server {
    fn shell(&self, _fs: &str) -> Option<ShellTarget> {
        Some(ShellTarget { run: self.0.clone(), root: String::new() })
    }

    fn rsync_remote(&self, _fs: &str) -> Option<RsyncRemote> {
        RsyncRemote::new(&self.0, "")
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [local_dir, name, remote_dir, ssh @ ..] = &args[..] else {
        return Err("usage: upload <LOCAL_DIR> <NAME> <REMOTE_DIR> <SSH_COMMAND>...".into());
    };
    let local_dir = std::fs::canonicalize(local_dir)?;
    let local_dir = local_dir.to_str().ok_or("the local directory is not UTF-8")?;
    let engines = Engines::new(Some(Arc::new(Server(ssh.to_vec()))));
    let transfer = Transfer {
        kind: Kind::Copy,
        src_dir: Place::new("/", local_dir.trim_start_matches('/')),
        name: name.clone(),
        is_dir: std::fs::metadata(format!("{local_dir}/{name}"))?.is_dir(),
        dst_dir: Some(Place::new("server:", remote_dir.as_str())),
        overwrite: true,
        keep_permissions: false,
    };
    // None: neither side has an rsync 3.1 or newer, so the transfer is the caller's.
    let started =
        engines.start(&transfer).ok_or("rsync 3.1 or newer is needed on both sides")??;
    let mut active = started.active;
    loop {
        let (stats, end) = active.poll();
        eprintln!("{} of {} bytes, {} files done", stats.bytes, stats.total_bytes, stats.transfers);
        if let Some(end) = end {
            return Ok(end?);
        }
        sleep(Duration::from_millis(500));
    }
}
```

It is the example `upload`:

```bash
cargo run --example upload -- <LOCAL_DIR> <NAME> <REMOTE_DIR> ssh -o BatchMode=yes <USER>@<HOST>
```

| Module | What it does |
| --- | --- |
| `transfer` | One copy, move or delete, by whichever of the modules below fits it |
| `rclone` | rclone's rc calls, built in or over HTTP |
| `resume` | Resumable copies onto the local disk or an sftp server, from anything rclone reads |
| `rsync` | rsync's command line, a running rsync and its progress |
| `command` | `rm`, `mv`, `cp` and rsync run on a server, and whether a server has `sh` and rsync |
| `sftp` | Removing a directory, and reading and writing files over sftp |
| `shell` | A server's directories as a shell reaches them |

### Logging In

librse logs in nowhere. It takes an ssh command, its destination last, that reaches the
server without asking anything. With a key or an agent that is:

```bash
ssh -o BatchMode=yes <USER>@<HOST>
```

For a password or a one-time code, open a master connection first, which asks once:

```bash
ssh -M -S <SOCKET> -o ControlPersist=yes -fN <USER>@<HOST>
```

Then give librse `ssh -S <SOCKET> -o BatchMode=yes <USER>@<HOST>`, and close the
connection when done:

```bash
ssh -S <SOCKET> -O exit <USER>@<HOST>
```

### Names Left Beside a Target

Until a file is whole, it is kept beside its target under another name:

- `.rse-partial/`: a file rsync was stopped in the middle of
- `<NAME>.rse-partial`: a file copied without rsync
- `.rse-copy.<number>`: a copy inside a server

`Names::new` sets other names. Two programs that use the same names go on from what the
other left.

## Performance

Copies without rsync, in seconds, beside rclone's own copy, which does not resume:

| Copy | librse | rclone |
| --- | --- | --- |
| On one machine, 2 GiB | 1.466 | 3.579 |
| To sftp, 5000 files of 4 KiB | 2.632 | 4.060 |
| From sftp, 5000 files of 4 KiB | 2.578 | 3.983 |
| From sftp 20 ms away, 256 MiB | 1.211 | 1.143 |
| From FTP 20 ms away, 2 GiB | 4.880 | 5.245 |
| From WebDAV 20 ms away, 2 GiB | 3.345 | 3.318 |
| From S3 20 ms away, 2 GiB | 6.675 | 6.078 |

All 23 measurements and their conditions are in
[performance.md](https://github.com/lutianyu2001/remote-sync-explorer/blob/main/docs/performance.md).

## Testing

```bash
cargo test -p librse
```

## Compatibility

Tested on Ubuntu 24.04 with rsync 3.2.8 and OpenSSH 9.6p1.

## Disclaimer

This project is not affiliated with, endorsed by, or sponsored by rsync or its maintainers. "rsync" refers to the software developed by the rsync project (https://github.com/RsyncProject/rsync) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by OpenSSH or its maintainers. "OpenSSH" refers to the software developed by the OpenBSD Project (https://www.openssh.com) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by rclone or its maintainers. "rclone" refers to the software developed by Nick Craig-Wood (https://github.com/rclone/rclone) and is referenced here solely for descriptive purposes.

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
