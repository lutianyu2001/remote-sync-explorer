# librse

<p align="right">
    <a href="../README.md">English</a> | <strong>中文</strong>
</p>

[![License](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](https://opensource.org/licenses/Apache-2.0)<br>
[![CI](https://github.com/lutianyu2001/remote-sync-explorer/actions/workflows/ci.yml/badge.svg)](https://github.com/lutianyu2001/remote-sync-explorer/actions/workflows/ci.yml)

Library of remote sync engine（librse）是一个远程同步引擎库，用于在服务器和云存储上复制、移动和删除文件。服务器装有 rsync 时，它通过系统的 `ssh` 调用 [rsync](https://rsync.samba.org)；其他情况则使用 [rclone](https://rclone.org)，内置的或已安装的均可。

终端文件管理器 [rse](https://github.com/lutianyu2001/remote-sync-explorer) 通过它完成传输。

## 目录

- [特性](#特性)
- [前置要求](#前置要求)
- [安装](#安装)
- [用法](#用法)
- [性能](#性能)
- [测试](#测试)
- [兼容性](#兼容性)
- [免责声明](#免责声明)
- [许可证](#许可证)

## 特性

- 在本地磁盘与服务器之间复制和移动文件，只发送发生变化的部分。
- 传输中断后可以从断点继续：使用 rsync 时可以续传；不使用 rsync 时，从 rclone 能读取的任何存储传到本地磁盘或 sftp 服务器也可以续传。
- 下载大文件时最多同时使用 4 个连接。
- 报告任务的字节数、速度、剩余时间和当前正在处理的文件。
- 通过本机在两台服务器之间复制和移动文件。
- 在服务器内部用该服务器自身的一条命令完成删除、移动和复制。
- 在不运行任何命令的服务器上，仅通过 sftp 删除目录，同时进行 64 个请求。
- 在本机停止传输时，会停止服务器上的工作。
- 无论服务器的登录 shell 是什么，都能处理任意文件名。
- 其余一切交给 rclone（内置的或已安装的），覆盖 rclone 支持的所有存储。

## 前置要求

- Linux 或 macOS
- Rust ≥1.88
- OpenSSH 的 `ssh`
- 本机和服务器均需安装 rsync ≥3.1
- 用于构建内置 rclone 的 Go 和 C 工具链，或已安装的 rclone ≥1.72

## 安装

```bash
cargo add librse
```

`librclone` 特性默认启用，它将 rclone 编译进来，首次构建耗时一分钟或更久。关掉它就不需要 Go，librse 改为使用机器上已安装的 rclone：

```bash
cargo add librse --no-default-features
```

`rclone::Rcd::start` 在后台运行它，直到程序结束；没有安装或版本太旧时会返回相应的错误。`rclone::Http` 则调用已在运行的 `rclone rcd`。只有内置的 rclone 才会分块发送文件。从 rclone v1.76.1 起，外部 rclone 只能续传来自本机路径的复制，以及来自其配置文件中远端且不附加选项的复制。

## 用法

将 `<LOCAL_DIR>/<NAME>` 复制到服务器上的 `<REMOTE_DIR>/<NAME>`，并打印进度：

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

这就是示例 `upload`：

```bash
cargo run --example upload -- <LOCAL_DIR> <NAME> <REMOTE_DIR> ssh -o BatchMode=yes <USER>@<HOST>
```

| 模块 | 功能 |
| --- | --- |
| `transfer` | 一次复制、移动或删除，由下列模块中合适的一个执行 |
| `rclone` | rclone 的 rc 调用，内置或通过 HTTP 发起 |
| `resume` | 从 rclone 能读取的任何位置复制到本地磁盘或 sftp 服务器，支持续传 |
| `rsync` | rsync 的命令行、正在运行的 rsync 及其进度 |
| `command` | 在服务器上运行 `rm`、`mv`、`cp` 和 rsync，以及检查服务器是否装有 `sh` 和 rsync |
| `sftp` | 通过 sftp 删除目录、读写文件 |
| `shell` | 通过 shell 访问服务器上的目录 |

### 登录

librse 不负责登录。它接收一条 ssh 命令，目标地址放在最后。这条命令需要在不询问任何信息的情况下连接到服务器。使用密钥或 agent 时，命令如下：

```bash
ssh -o BatchMode=yes <USER>@<HOST>
```

使用密码或一次性验证码时，先建立一条主连接，这条连接只会询问一次：

```bash
ssh -M -S <SOCKET> -o ControlPersist=yes -fN <USER>@<HOST>
```

然后把 `ssh -S <SOCKET> -o BatchMode=yes <USER>@<HOST>` 交给 librse，完成后关闭连接：

```bash
ssh -S <SOCKET> -O exit <USER>@<HOST>
```

### 目标旁的临时文件名

在文件完整之前，它会以另一个名称保存在目标旁边：

- `.rse-partial/`：rsync 传输到一半时被停止的文件
- `<NAME>.rse-partial`：不经 rsync 复制的文件
- `.rse-copy.<number>`：服务器内部的副本

`Names::new` 用于设置其他名称。使用相同名称的两个程序，会从对方留下的内容继续下去。

## 性能

下表是不使用 rsync 时的复制耗时（单位为秒），与 rclone 自带的复制对比，后者不支持断点续传：

| 复制场景 | librse | rclone |
| --- | --- | --- |
| 单机，2 GiB | 1.466 | 3.579 |
| 复制到 sftp，5000 个 4 KiB 文件 | 2.632 | 4.060 |
| 从 sftp 复制，5000 个 4 KiB 文件 | 2.578 | 3.983 |
| 从延迟 20 ms 的 sftp 复制，256 MiB | 1.211 | 1.143 |
| 从延迟 20 ms 的 FTP 复制，2 GiB | 4.880 | 5.245 |
| 从延迟 20 ms 的 WebDAV 复制，2 GiB | 3.345 | 3.318 |
| 从延迟 20 ms 的 S3 复制，2 GiB | 6.675 | 6.078 |

全部 23 项测量结果及其条件见 [performance.md](https://github.com/lutianyu2001/remote-sync-explorer/blob/main/docs/zh_CN/performance.md)。

## 测试

```bash
cargo test -p librse
```

## 兼容性

已在 Ubuntu 24.04 上使用 rsync 3.2.8 和 OpenSSH 9.6p1 测试。

## 免责声明

This project is not affiliated with, endorsed by, or sponsored by rsync or its maintainers. "rsync" refers to the software developed by the rsync project (https://github.com/RsyncProject/rsync) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by OpenSSH or its maintainers. "OpenSSH" refers to the software developed by the OpenBSD Project (https://www.openssh.com) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by rclone or its maintainers. "rclone" refers to the software developed by Nick Craig-Wood (https://github.com/rclone/rclone) and is referenced here solely for descriptive purposes.

## 许可证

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
