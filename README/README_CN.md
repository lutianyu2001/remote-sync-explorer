# remote-sync-explorer

<p align="right">
    <a href="../README.md">English</a> | <strong>中文</strong>
</p>

[![License](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](https://opensource.org/licenses/Apache-2.0)
[![Release](https://img.shields.io/github/v/release/lutianyu2001/remote-sync-explorer)](https://github.com/lutianyu2001/remote-sync-explorer/releases/latest)
[![Crates.io Version](https://img.shields.io/crates/v/rse)](https://crates.io/crates/rse)

[![CI](https://github.com/lutianyu2001/remote-sync-explorer/actions/workflows/ci.yml/badge.svg)](https://github.com/lutianyu2001/remote-sync-explorer/actions/workflows/ci.yml)
[![audit](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Faudit.json)](../SECURITY.md#ci)
[![pins](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fpins.json)](../xtask/src/pins.rs)

remote-sync-explorer（命令为 `rse`）是一个双栏终端文件管理器，可以浏览本地磁盘、远程服务器和任何 [rclone](https://rclone.org) 远程。在本地磁盘和装了 [rsync](https://rsync.samba.org) 的 sftp 服务器之间，它用 rsync 传输，改过的文件只传改动的部分；其余情况都用 rclone。只要目标端允许，中断的传输都会从停下的地方接着传。

## 目录

- [概述](#概述)
- [功能特性](#功能特性)
- [同类产品对比](#同类产品对比)
- [安全审计](#安全审计)
- [前置要求](#前置要求)
- [安装](#安装)
- [用法](#用法)
- [哪个程序做哪件事](#哪个程序做哪件事)
- [配置](#配置)
- [语言](#语言)
- [通过 OpenSSH 使用 SFTP](#通过-openssh-使用-sftp)
- [测试](#测试)
- [兼容性](#兼容性)
- [免责声明](#免责声明)
- [许可证](#许可证)
- [作者](#作者)

## 概述

每个窗格显示一个位置，可以在两个窗格之间复制、移动、删除、重命名和新建目录，传输队列会实时显示进度。rclone 以静态库的形式编译进程序，所以发布版只有一个名为 `rse` 的二进制文件；rsync 用的是服务器和你系统里自带的，rse 从不附带。

命令行这边，[lftp](https://lftp.yar.ru/) 已经做得很好了，但终端界面（TUI）的工具里我没有找到特别满意的，所以自己做了一个。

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

两个窗格、底部一排 F 键，以及不少按键本身（Tab、F5 到 F8、Ctrl+U、Ctrl+O、F10），用过 [Midnight Commander](https://midnight-commander.org)（mc）的人都会觉得眼熟。但 rse 并不是照着它做的：最开始设计 rse 的时候，我们压根不知道还有 mc 的存在，后来才偶然得知，果然好的设计心有灵犀。不过按键并不全都一样，[按键](#按键)一节列出了 rse 的按键，并把 mc 的放在旁边。如果你的手指熟悉的是 [vifm](https://vifm.info)，可以换成 [vi 模式](#vi-模式)，它的按键就是 vifm 的（`j` `k`、`gg` `G`、`dd`、`cw`、`:cd`、`/` 搜索，以及 `5j` 这样的计数）。

## 功能特性

- **远程**：浏览本地磁盘和 `rclone.conf` 中的每个远程；无需在 rclone 配置中添加任何内容。
- **按地址访问服务器**：`sftp://`、scp 的 `me@box:/path`、`ftp://`、`smb://` 和 `webdav://` 无需在 `rclone.conf` 中配置远程即可打开。
- **文件操作**：复制、移动、删除、重命名、新建目录。移动和删除始终需要确认，拖放也不例外。未开启覆写模式时，覆盖前会先询问。操作进入队列时会检查目标，每次传输开始时还会再检查一次，并且两次传输绝不会同时写入同一个文件。对于在窗格中列出之后已从源端消失的条目，程序会在执行任何操作之前列出它们的名称。
- **两套键位**：默认使用 mc 的 F 键和单字母键，可在配置文件中修改；也可以使用 vi 模式，兼容 vifm 的按键、`:` 命令和 `/` 搜索。
- **两种引擎**：在本地磁盘与通过系统 ssh 访问、且装有 `rsync` 的 sftp 服务器之间使用 rsync（增量传输，沿用同一登录），其他情况使用 rclone。两台这样的服务器之间，其中一台上的 rsync 会通过 rse 与另一台上的 rsync 通信，复用 rse 已有的登录。两台服务器都不会登录对方，也不会进行 agent 转发；一棵包含大量小文件的目录树会作为一条流传输，而不必为每个文件往返一次。在本地磁盘上或一台这样的服务器内部，执行删除，或移动到一个尚未被占用的名称，都会交给该机器自带的 `rm -rf` 或 `mv` 完成，一条命令即可，而不像 rclone 那样为每个文件往返一次。如果服务器不能执行任何命令（登录账户仅允许使用 sftp），就没有 `rm` 可以调用。此时 rse 会自行通过 sftp 删除目录，在同一个会话中最多可同时进行 64 个请求；而 rclone 每个连接只发送一个请求，并等待其应答。在这样一台服务器内部复制，或将文件移动到已有内容上时，操作都不会离开该服务器；rclone 则会把每个文件下载下来再重新上传。服务器自带的 rsync（3.1 或更高版本）会完成这些操作，并显示进度、支持断点续传，合并方式也与两台机器之间相同。没有 rsync 3.1 或更高版本、但有 shell 的服务器，会用自带的 `cp` 复制到一个尚未被占用的名称，并逐个文件合并到已有内容中，每个文件同样由服务器的 `cp` 复制。底行会标明两个窗格之间复制所使用的引擎。
- **断点续传**：已停止的文件会从停止的位置继续传输。使用 rsync 时可以续传；使用 rclone 时，如果目标是本地磁盘或通过系统 ssh 访问的 sftp 服务器，也可以续传（从任意远程下载到本地磁盘均可续传）。完全相同的文件会被跳过。
- **大文件下载**：最多同时使用 4 个连接；另见与 rclone 自带复制的[速度对比](../docs/zh_CN/performance.md)。
- **传输队列**：任务会并发运行，并显示字节数、速度和剩余时间，最新的任务排在前面，可以逐个取消或重试，已完成的任务也可以重做，重做过的任务前面标着（已重做）；双击某个任务，会显示它何时入队、何时结束，以及每次重做何时运行、是否成功。任务失败后会自动重试，每次等待时间都会翻倍；如果仍然失败，窗口会变红，并询问是立即重试、分块重试并由目标端拼合，还是稍后重试。只要窗格中显示着任务的两端，任务就会运行（删除任务只需显示它执行删除的那一端）；在窗格中打开其他位置会让任务暂停，返回后继续运行。未完成的任务会保留到下次启动。如果无法续传的传输仍在运行，离开或退出时程序会先列出将要从头开始的文件的名称。
- **鼠标**：单击、双击、滚轮、滚动条，Ctrl+单击或右键单击可标记，Alt+单击可标记一个范围，拖动可复制或移动。
- **通过 OpenSSH 使用 SFTP**：`~/.ssh/config` 中的配置（ProxyJump、证书、硬件密钥）会生效，每台服务器共用一个登录。
- **终端**：Ctrl+O 会在活动窗格下方打开你的 shell，并定位到该窗格所在的目录。这个目录可能在本地磁盘上，也可能在通过同一 ssh 登录访问的服务器上。每个窗格都有自己的终端，Ctrl+S（或 `⇅` 按钮）会让终端与所在窗格保持在同一目录，无论哪一方切换目录。
- **语言**：英语和简体中文，跟随系统的区域设置。

## 同类产品对比

rse 和与它最接近的几个程序放在一起比较，每个程序都按它的文档对所列版本的说明来填（2026-12-05 核对）。“FUSE”表示这个程序只能通过用 FUSE 挂载的文件系统（sshfs、curlftpfs 之类）访问服务器，需要你自己先挂载好。

| | rse | [lftp](https://lftp.yar.ru/) 4.9.3 | [mc](https://midnight-commander.org) 4.8.33 | [vifm](https://vifm.info) 0.14.5 | [termscp](https://github.com/veeso/termscp) 1.2.3 | [yazi](https://github.com/sxyazi/yazi) 26.9.1 | [far2l](https://github.com/elfmz/far2l) 2.9.1 |
|---|---|---|---|---|---|---|---|
| 界面 | TUI | 命令行 | TUI | TUI | TUI | TUI | TUI |
| 双窗格 | 有 | 无 | 有 | 有 | 有 | 无（标签页） | 有 |
| SFTP | 有 | 有 | 有 | FUSE | 有 | 有 | 有 |
| FTP | 有 | 有 | 有 | FUSE | 有 | 无 | 有 |
| SMB | 有 | 无 | 无 | FUSE | 有 | 无 | 有 |
| WebDAV | 有 | 仅 HTTP | 无 | FUSE | 有 | 无 | 有 |
| S3 和云存储 | rclone 的所有后端（S3、Google Drive、OneDrive 等） | 无 | S3，通过脚本 | FUSE | S3、Google Cloud Storage | 无 | S3 |
| 通过 OpenSSH 和 `~/.ssh/config` 连接 SFTP | 有 | 有 | 仅 `sh://` | 通过 sshfs | 自带 SSH 库，读一个配置文件 | 无 | 通过 libssh |
| 浏览的同时在后台传输 | 有，带队列 | 有（`&`、`queue`） | 复制和移动 | 有（`:copy &`） | 进度面板 | 有 | 有 |
| rsync 增量传输 | 有 | 无 | 无 | 无 | 无 | 无 | 无 |
| vi 键位 | vi 模式 | — | 可选的键位文件 | 有 | 无 | 有 | 无 |
| 界面内的终端 | 有 | `!` 启动 shell | 有 | `:shell`，会离开界面 | 有 | 无 | 有 |
| 鼠标 | 有 | — | 有 | 可选 | 无 | 有 | 有 |
| 简体中文界面 | 有 | 有 | 有 | 无 | 无 | 无 | 无 |
| 协议 | Apache-2.0 | GPL-3.0-or-later | GPL-3.0-or-later | GPL-2.0-or-later | MIT | MIT | GPL-2.0 |

我自己用的：

- 远程，命令行：[lftp](https://lftp.yar.ru/)
- 远程，终端界面：rse
- 本地，终端界面、vi 风格：[vifm](https://vifm.info)

## 安全审计

[![review](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Freview.json)](../audit/reviews)
[![deny](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fdeny.json)](https://github.com/lutianyu2001/remote-sync-explorer/actions/workflows/audit.yml)
[![vet](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fvet.json)](../audit/vet)
[![geiger](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fgeiger.json)](../audit/geiger)
[![miri](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fmiri.json)](../audit/miri)
[![asan](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fasan.json)](../audit/asan)
[![coverage](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fcoverage.json)](../audit/coverage)
[![kani](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Fkani.json)](../audit/kani)
[![fuzz](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Flutianyu2001%2Fremote-sync-explorer%2Fbadges%2Ffuzz.json)](../audit/fuzz)

rse 会处理密码、ssh 登录以及远程服务器上的文件，因此其代码已经过安全审计。审计由项目维护者完成，而非独立第三方。这能增强对代码的信心，但不构成保证。审计并非只做一次，而是会反复进行。最新结果存放在 [`audit/`](../audit) 中，随代码一起提交。上方的徽章（所有徽章的标题下都标有 `audit`）显示各项审计在 main 分支的代码上是否仍然成立。每次发布时，CI 都会重新运行那些结果不再成立的部分（模糊测试每个目标需要四小时，Kani 和 Miri 需要数分钟）。[SECURITY.md](../SECURITY.md) 介绍每个部分及其运行方式，[SUPPLY_CHAIN.md](../SUPPLY_CHAIN.md) 则介绍依赖项。以下数据来自 2026-11-02 的运行结果。

| 领域 | 审计内容 | 范围 |
|---|---|---|
| 威胁模型 | 人工审查外部输入或机密进入 rse 的每一处，并记录每项决策 | SECURITY.md 记录了 24 项决策：密码的去向、主机密钥（也包括回退到 rclone 内置 ssh 之后的主机密钥）、服务器能让 ssh 执行哪些操作、混入 ssh 的选项、固定的主机密钥、私有 ssh-agent 中的内联密钥、明文 http 上的 `--rcd`、文件权限、屏幕上显示的来自服务器的名称和文本、覆盖写入、rsync 的命令行、本机自带的 `rm`、`mv` 和 `cp`、续传文件、保存的队列 |
| `unsafe` 代码 | rse 禁止 `unsafe`，只有按名称允许使用 `unsafe` 的函数除外；每个包含 `unsafe` 的文件都有审查，文件每次改动后都会重新审查 | 15 个代码块，每块都是一个没有安全写法的调用（涉及 librclone、`setlocale`、`sigaction`、signal-hook-registry、`pre_exec`），每块都注明了其健全性依据；由十位独立审查者审查（[`audit/reviews/`](../audit/reviews)），未发现未定义行为 |
| AddressSanitizer | 调用 librclone 的集成测试使用 AddressSanitizer 构建，后者能在运行时检测无效内存访问和内存泄漏 | 8 个测试程序，未发现错误（2026-11-09） |
| 依赖项 | 来源、许可证、已知漏洞、已停止维护和被撤回的 crate（cargo-deny）；对每个 crate 的审计（cargo-vet）；使用带校验和的源码离线构建 | 已审计 205 个 crate，所使用的审计包括从 Mozilla、Google 和 Bytecode Alliance 导入的审计，以及我们自己的 194 份；没有豁免项。漏洞每天都会重新查询 |
| 测试 | 单元测试、屏幕快照测试和集成测试，包括针对私有 `sshd` 的 ssh 登录 | 268 项测试，行覆盖率达到 93%，分支覆盖率达到 80% |
| Miri | 不需要进程、套接字或网络的模块，其测试在 Miri 下运行，Miri 可检测未定义行为 | 13 个模块中的 74 项测试 |
| 模糊测试 | 向每个不可信文本读取器输入随机内容，并对照 SECURITY.md 中的不变量进行检查 | 6 个目标（地址、ssh 选项、rsync 的命令行和输出、屏幕上显示的文本、配置文件、密码），每个目标运行一小时，每个目标的输入量为 160 万到 6500 万个 |
| Kani 证明 | 在界限内对每个输入证明各项性质 | 鼠标命中测试对所有输入都不会溢出（3 秒，105 MiB）；最多 7 字节的按键名称不会在字符中间被截断（75 秒，1008 MiB） |
| 发布构建 | `overflow-checks = true` | 整数溢出会让 rse 停止运行，而不是回绕 |

这不能说明以下内容：

- Rust 能排除 rse 自身代码中的内存错误，但不能排除逻辑错误；逻辑错误要靠审查和测试来发现。
- 默认构建的 128 个 crate 中，有 60 个使用了 `unsafe` 代码。这些代码依靠其作者和上述审计，而不是 rse 的测试、Miri 或 Kani。
- 编译进 rse 的 rclone 是 Go 代码，上述检查都不覆盖它，只有 rse 自己在 `librse/librclone-rse/` 中的 rc 调用例外；这些调用由 `go vet` 和 `go test` 检查，而 Go 下载模块时会对照 `librse/librclone-rse/go.sum` 校验这些模块。
- Kani 只能在界限内证明性质，模糊测试则只尝试样本。以下内容没有得到证明：对经过混淆的密码的解码，以及地址、ssh 选项、连接字符串和配置文件的读取器；对每个短输入的测试和模糊测试会检查它们。

## 前置要求

- Linux，或 macOS 13 或更高版本（Intel 或 Apple Silicon）；不支持 Windows。
- Rust ≥1.88。
- Go ≥1.26（rclone v1.75 要求），需位于 `PATH` 中，或通过 `GO` 环境变量指定。
- 用于 cgo 的 C 工具链（`cc`）；**不需要** libclang。
- 首次构建时需要通过网络访问 Go 模块代理。
- OpenSSH ≥8.4，用于通过系统 `ssh` 提示输入密码和一次性验证码（可选）。
- rsync ≥3.1，用于通过 rsync 进行传输（可选；未安装 rsync 时由 rclone 完成传输）。macOS 自带的 `rsync` 是 openrsync，rse 不会使用它，因此需要安装 rsync，例如通过 Homebrew。服务器端只需要任意一种 `rsync`，openrsync 也可以。在两台服务器之间传输时，本机无需安装 rsync。其中一台服务器上必须有 rsync ≥3.1，另一台有任意版本的 rsync 即可。

## 安装

### 从 crates.io 安装（推荐）

1. 安装 Rust、Go 和 C 工具链（见[前置要求](#前置要求)）。
2. 安装 `rse`：

   ```bash
   cargo install --locked rse
   ```

首次构建会编译 rclone 和 `librse/librclone-rse/` 里 rse 自己加的部分，需要一分钟以上。因为包含了整个 rclone，二进制文件约 90–115 MB。构建时会用 `librclone.h` 核对手写的绑定，rclone 导出的四个函数一旦变化，构建就会失败；在 glibc 上，rse 手写声明的那个 libintl 函数也会这样核对。

### 从发布的压缩包安装

每个 [GitHub release](https://github.com/lutianyu2001/remote-sync-explorer/releases) 都附有构建好的压缩包，分别给 x86_64 的 Linux 和 Apple 芯片的 macOS，不需要 Rust 和 Go。下载适合你系统的那个，解压后运行里面的 `install.sh`：

```sh
tar xzf rse-<VERSION>-<SYSTEM>.tar.gz
cd rse-<VERSION>-<SYSTEM>
sudo ./install.sh
```

`<VERSION>` 和 `<SYSTEM>` 照压缩包的文件名填，例如 `rse-0.2.0-linux-x86_64.tar.gz`（只是举例）。这样会装到 `/usr/local`：`rse` 装进 `bin`，手册装进 `share/man`，`man rse` 能找到，README 和许可证装进 `share/doc/rse`。不想用 `sudo`、只给自己装时，指定一个你自己的目录：

```sh
./install.sh --prefix=$HOME/.local
```

`--bindir`、`--mandir`、`--docdir` 和 `--libdir` 可以把各部分放到别处，`--destdir=<DIR>` 把整个安装放到 `<DIR>` 下，供打包用；`--help` 会列出这些选项。`bin` 目录不在 `PATH` 里时，脚本会提示。新版本的压缩包照样安装，会替换旧的。

脚本把装下的每个文件记在 `<PREFIX>/lib/rse/manifest` 里，并在旁边留下一个 `uninstall.sh`，不需要压缩包就能删掉它们：

```sh
sudo /usr/local/lib/rse/uninstall.sh
```

（装在 `~/.local` 时是 `~/.local/lib/rse/uninstall.sh`。）压缩包里的 `uninstall.sh` 和 `./install.sh --uninstall` 接受和安装时相同的 `--prefix`。`~/.config/rse` 里的设置和书签会保留。脚本是纯 POSIX `sh`。

### 从源码构建

```bash
cargo --config net.offline=false vendor --locked --versioned-dirs --sync fuzz/Cargo.toml vendor
cargo build --release --locked
```

构建时的环境变量（两种方式都适用）：

| 变量 | 作用 |
|----------|--------|
| `RSE_RCLONE_VERSION` | 换用其他 rclone 版本构建（默认是 `librse/librclone-rse/go.mod` 固定的 `v1.75.2`）；Go 会下载它 |
| `RSE_LIBRCLONE_DIR` | 存放预先构建好的 `librclone.a` 和 `librclone.h` 的目录；完全跳过 Go 构建（离线构建、打包） |
| `GO` | 使用的 Go 程序 |
| `GOTOOLCHAIN` | 原样传给 Go；未设置时 rse 将其设为 `local`，这样 Go 版本过旧时会直接报错，而不是去下载工具链 |
| `MACOSX_DEPLOYMENT_TARGET` | 构建产物能运行的最低 macOS 版本；`.cargo/config.toml` 设为 `13.0`，即内置 Go 运行时支持的最低版本 |
| `CC_<target>` / `TARGET_CC` | cgo 为目标平台使用的 C 编译器，例如 `CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc` |

注：发布的二进制文件包含 rclone（MIT）及其 Go 依赖，必须随附它们的协议文本。`scripts/third-party-licenses.sh` 会收集 Rust 和 Go 依赖的协议文本（需要 `cargo-about` 和 `go-licenses`）；构建时把 `THIRD_PARTY_LICENSES` 指向它生成的 `licenses.txt`，这些文本就会嵌进程序，由 `rse --licenses` 打印，其他构建只打印一句说明。其中有 LGPL-3.0 和 MPL-2.0 的 Go 模块，它们的源码随发布包一起提供，见 [SUPPLY_CHAIN.md](../SUPPLY_CHAIN.md#licenses-in-a-release)。

### 交叉编译

`GOOS` 和 `GOARCH` 跟随 cargo 的目标平台，所以 librclone 会和 rse 一起交叉编译：

```bash
rustup target add aarch64-apple-darwin
cargo build --release --locked --target aarch64-apple-darwin
# → target/aarch64-apple-darwin/release/rse
```

在 macOS 的两种架构之间不需要别的设置：cgo 会使用 `clang -arch <arch>`。编译到其他 Linux 架构时，cgo 使用 `<arch>-linux-gnu-gcc`（x86 用 `i686`，arm 在后面加上 ABI，例如 `arm-linux-gnueabihf-gcc`），除非用 `CC_<target>` 另行指定，rustc 也需要用同一个编译器作为链接器（`CARGO_TARGET_<TRIPLE>_LINKER`）。musl 目标请用[不需要 Go 的构建](#不用-go已安装的-rclone)：内嵌 rclone 的 rse 在 musl 上无法启动，因为以 C 静态库链接进来的 Go 运行时要从初始化函数的参数里读取命令行参数，而 musl 不传这些参数。两个 macOS 构建可以合并成一个通用二进制文件：

```bash
lipo -create -output rse <x86_64 rse> <arm64 rse>
```

### 不用 Go：已安装的 rclone

这种构建不内置 rclone，而是在后台启动 `PATH` 中的 rclone（v1.72 或更高版本），退出时将其停止：

```bash
cargo build --release --locked --no-default-features
```

它可以续传中途停止的文件，但不提供分块重试。使用 rclone v1.76.1 或更高版本时，有两种来源会从头开始传输：没有 rsync 的服务器，以及 `ftp://me@box/pub` 这样的地址。

### 已在运行的 rclone

任何构建都可以使用你自己运行的 `rclone rcd`，无论它在本机还是在其他机器上：

```bash
rclone rcd --rc-serve --rc-user <user> --rc-pass <password> &
RCLONE_RC_PASS=<password> rse --rcd http://localhost:5572 --rc-user <user>
```

明文 `http://` 只允许连接本机（`localhost`、`127.0.0.1`、`[::1]`）；其他机器上的 rcd 需要 `https://`（`rclone rcd --rc-cert … --rc-key …`）。只有本机上带 `--rc-serve` 的 rcd 会续传中途停止的文件，而且任何 rcd 都不提供分块重试。

### 手册

`rse --man` 按界面语言输出手册 `man rse`。要把英文版和中文版放到 `man` 能找到的地方，即 `rse` 所在目录的旁边（`cargo install` 之后是 `~/.cargo/share/man`）：

```bash
man_dir="$(dirname "$(command -v rse)")/../share/man"
mkdir -p "$man_dir/man1" "$man_dir/zh_CN/man1"
rse -c ui.language=en --man > "$man_dir/man1/rse.1"
rse -c ui.language=zh-CN --man > "$man_dir/zh_CN/man1/rse.1"
```

之后在 `zh_CN` 区域设置下，`man rse` 显示中文版。发布的压缩包里，两份都在 `man/` 下。

## 用法

```text
rse [--config <PATH>] [-c <KEY=VALUE>]... [--bookmarks <FILE>] [--rclone-config <PATH>]
     [--ask-password] [--forget-password <LOGIN>] [--rcd <URL> --rc-user <USER> --rc-pass <PASS>]
     [-T] [--version] [--licenses] [--man] [-h] [LEFT] [RIGHT]
```

- `LEFT`
    - 左侧窗格的初始位置，例如 `~/work`
- `RIGHT`
    - 右侧窗格的初始位置，例如 `nas:backup`。单独给出远程时，它会在右侧窗格打开，而不是在左侧
- `--config <PATH>`（默认：`~/.config/rse/config.toml`）
    - remote-sync-explorer 配置文件
- `-c`, `--set <KEY=VALUE>`
    - 为本次运行设置一项配置，例如 `ui.show_hidden=true`；可以多次给出（见[配置](#配置)）
- `--bookmarks <FILE>`（默认：`~/.config/rse/bookmarks.toml`）
    - 使用指定书签文件代替默认文件；见[书签](#书签)
- `--rclone-config <PATH>`
    - rclone 配置文件
- `--ask-password`
    - 启动前询问 rclone 配置的密码
- `--forget-password <LOGIN>`
    - 忘记为 `LOGIN`（`user@host`）记住的 ssh 密码并退出
- `--rcd <URL>`
    - 使用已在运行的 `rclone rcd`
- `--rc-user <USER>`、`--rc-pass <PASS>`
    - `--rcd` 的用户名和密码；未给出时会读取 `RCLONE_RC_USER` 和 `RCLONE_RC_PASS`，这样密码不会出现在 `ps` 中
- `-T`, `--no-terminal`
    - 关闭[终端](#终端)：本地和服务器上都无法打开 shell
- `--version`
    - 打印 remote-sync-explorer 和 rclone 的版本
- `--licenses`
    - 打印 remote-sync-explorer 及其内置第三方代码的许可证
- `--man`
    - 以界面语言打印手册（`man rse`），见[手册页](#手册)
- `-h`, `--help`
    - 打印帮助。`rse help` 也打印帮助，这是有意的：名为 `help` 的目录要写成 `./help` 来打开

加密的 rclone 配置在 rse 启动前需要输入密码。可以使用 `--ask-password`，或者在启动 rse 的 shell 中导出 `RCLONE_CONFIG_PASS`。

### 快速开始

1. 运行 `rse`。左侧窗格显示你的主目录，右侧窗格显示你的第一个 rclone 远程（或者再次显示你的主目录）；`rse ~/work sftp://me@box/srv` 则会从这两个位置开始。
2. 用方向键（或 `j` 和 `k`）移动，按 Enter 打开目录，按 Backspace 返回上一级。Tab 在两个窗格之间切换。
3. 要打开服务器，按 `:` 并输入其地址，例如 `sftp://me@box/srv`（见[位置与地址](#位置与地址)）。要打开某个 rclone 远程，按 F9（或 `g`）会打开一个列表，其中包含本地磁盘和 `rclone.conf` 中的远程；输入内容可以缩小范围，按 Enter 打开选中的一项。远程通过 `rclone config` 添加；没有远程时，列表会说明这一点。
4. 按 Space 标记条目，再按 F5 将它们复制到另一个窗格显示的目录，或按 F6 移动到那里。没有标记任何条目时，会复制光标所在的条目。传输窗口显示进度，按 Ctrl+T 进入后可以取消或重试任务。
5. `?` 列出所有按键，`man rse` 包含完整手册（见[手册页](#手册)）。按 F10（或 `q`）退出。

屏幕从上到下依次为：每个窗格上方的地址行；窗格本身，其最后一行显示筛选条件和光标所在条目的完整名称，刷新（Ctrl+R 或 ↻）后还会在几秒内显示刷新何时结束以及有哪些变化；窗格下方各自打开的[终端](#终端)（Ctrl+O）；传输窗口；按键提示，右侧以反显显示两个窗格之间复制会使用的引擎（`rsync` 或 `rclone`），窗口足够宽时旁边还会显示 rse 的版本；以及消息行，消息会在这里显示几秒（错误显示更久；刚排队就结束的任务会在这里说明结果），输入法也会在这里显示正在组合的内容。

### 位置与地址

位置可以是本地路径（`~/x`、`/abs`、`relative`）或 rclone 路径（`nas:`、`nas:backup/2026`、`sftp:/absolute/path`）。远程照常通过 `rclone config` 管理。

名称按原样显示。无法显示的字符，例如控制字符、零宽空格或会重排文本的标记，会显示为 `�`。服务器列出的条目，如果名称可能跳出当前目录（`..`，或名称中含 `/`），会被略去，消息行会说明略去了多少个。

只给出一个位置时，如果它是远程或服务器地址，就会在右侧窗格打开，左侧窗格显示启动 rse 时所在的目录。例如 `rse sftp://me@box` 会把工作目录放在左侧，把 `box` 放在右侧。只给出本地路径时，它会在左侧打开。

也可以直接用地址打开服务器，不需要在 `rclone.conf` 中配置远程：

| 地址 | 打开方式 |
|---------|-------|
| `sftp://me@box/srv`，或 scp 的 `me@box:/srv` | 通过系统 `ssh` 使用 sftp（见[通过 OpenSSH 使用 sftp](#通过-openssh-使用-sftp)） |
| `ftp://me@box/pub`、`ftps://…` | FTP；`ftps` 使用 990 端口的隐式 TLS |
| `smb://me@nas/share/dir` | SMB；第一个名称是共享名 |
| `webdav://host/path`、`webdavs://…` | 通过 http 或 https 的 WebDAV（也支持 `dav://`、`davs://`） |

端口写在主机之后（`sftp://me@box:2222/srv`）。sftp 路径是绝对路径；`sftp://me@box/~/docs` 或不写路径都位于主目录，scp 的 `me@box:docs` 含义相同。没有指定用户时，FTP 以 `anonymous` 登录。

登录需要密码而地址中没有提供时，rse 会询问密码（对于在命令行给出的地址，会在启动前于终端中询问），并将它保存在内存中直到退出；列目录失败会忘记密码，因此下次尝试时会再次询问。`ftp://me:secret@box` 也可以使用，但会把密码留在 shell 历史记录中。

其他任何 rclone 后端都可以用连接字符串打开，例如 `:s3,provider=AWS,env_auth=true:bucket/path`。包含 `:` 或 `,` 的值要用 `'` 或 `"` 引起来，例如 `:sftp,ssh='ssh -p 2222 me@box':`。

### 地址栏

每个窗格上方有一排框：协议（`sftp://`、`smb://`、`s3://` 等，本地磁盘上为 `Local`）、[书签](#书签)星标、地址栏，以及一个按钮：`↻` 用于重新加载窗格（窗格打开[终端](#终端)时，该按钮左边还会有一个 `⇅` 按钮）。只有地址栏可以获得焦点（按键为 `1` 或 `3`）；它获得焦点时，旁边的框会一起高亮，点击协议框没有任何作用。路径过长、无法完整显示时，地址栏只在 `«` 后显示当前目录，与 Windows 资源管理器一样（`« photos`）；进入编辑状态后会显示完整路径。

在获得焦点的地址栏中按 Enter、在窗格中按 `:`，或点击地址栏，都会编辑地址。地址栏下方会打开一个窗口，并有一个箭头从地址栏指向该窗口，此时地址栏显示 `[修改中]`（终端太矮、放不下该窗口时，直接在地址栏中编辑）。地址过长、超出输入框时会滚动；两端出现高亮的 `<` 或 `>`，表示那里有文本被截断，与 readline 和 nano 一样。地址一旦改变，按钮会变成 `>`，按下后会前往该地址（与 Enter 相同；地址未改变时按 Enter 会重新加载）。按 Esc 或在别处点击会取消。在本地磁盘上，输入框中包含完整地址，协议框会跟随输入内容变化。输入 `ftp://` 会切换到该协议，在输入框开头按 Backspace 会退回，按 Ctrl+U 会清空输入框和协议。在远程或服务器上，输入框中只包含路径（`backup/2026`、`/srv`，sftp 服务器上登录用户的主目录为 `~/docs`；远程的根目录则留空），因此编辑路径不会离开该服务器；按 F9 或 `g` 可以选择另一个远程或本地磁盘。

无法连接到服务器或服务器拒绝登录时，其窗格会显示错误，并在下方显示服务器主机，形式为 `me@box:2222`（仅显示已设置的账号和端口）。按 Enter 或点击它会进入编辑；再次按 Enter 或点击 `>` 按钮，会在新主机上打开同一路径。如果主机没有改变，按 Enter 或点击 `↻` 按钮会重试原来的主机。无论哪种情况，rse 都会重新检测系统 ssh 能否连接该服务器，以及 rsync 能否[执行任务](#哪个程序做哪件事)。通过地址打开的服务器，以及 `sftp`、`ftp` 和 `smb` 远程，都可以更改主机。远程的新主机不会写入 `rclone.conf`。窗格会同时显示新主机（`nas,host=box:`），该远程的其他设置仍然生效，包括密码或密钥。如果远程自己指定了 `ssh` 命令，主机会写在该命令中，因此这里没有可更改的主机。

已标记条目的数量显示在窗格右下角（`[已选 2 项]`）。按 Esc 或点击窗格空白处会清除标记。

### 书签

地址栏左侧的星标显示当前窗格的地址是否已加入书签：已加入时显示 `★`，否则显示 `☆`。点击星标会把该地址加入书签，或移除书签。书签和地址栏一样，归属于创建它的窗格，在左侧窗格创建的书签只在左侧窗格列出。

按 `b`（[Vi 模式](#vi-模式)下为 `:bmarks`），或者右键单击、长按星标，都可以打开书签菜单。菜单分左右两半，分别位于两个地址栏下方。每一半列出其窗格当前所在服务器的书签：在本地磁盘上列出本地书签，在 `sftp://me@box` 上列出在那里创建的书签。光标起初位于活动窗格那一半；按 Tab 或 ←、→ 可以移到另一半。按 Enter 或点击会在那一半对应的窗格中打开书签，按 Delete 或 `d` 删除书签，按 Esc 关闭菜单。

书签会立即保存到 `~/.config/rse/bookmarks.toml`。每台服务器对应一个表（`local`、`nas:` 这样的远程，或 `sftp://me@box` 这样带登录信息的服务器地址），其中包含 `left` 和 `right` 两个地址列表。不会保存密码。

```toml
[local]
left = ["/home/sky/projects"]

["sftp://me@box"]
right = ["sftp://me@box/srv/www"]
```

`--bookmarks <FILE>` 会在该次运行中改用另一个文件。此时 rse 只读取和保存 `<FILE>`（创建第一个书签时会创建该文件），默认文件保持不变，因此可以为某个项目单独保留一组书签。

### 按键

默认模式的快捷键如下；[vi 模式](#vi-模式) 使用 vifm 的快捷键。所有快捷键都可以在配置文件中修改。F 键也有字母别名，供没有这些键的键盘使用；Alt 加数字也能代替 F 键，规则与 Midnight Commander 相同：1 到 9 分别对应 F1 到 F9，0 对应 F10，q 对应 F11，w 对应 F12（如果某个键已在配置中绑定，Alt 加该键仍按该绑定处理）。先按 Esc，随后在一秒内按数字，也同样表示 F 键；但 vi 模式例外，该模式下 Esc 之后的数字会开始计数。Esc 会先执行自身的功能；如果这次 Esc 关闭了对话框，就不会开始这样的组合。mc 列给出 Midnight Commander 为同一操作使用的按键，供熟悉 Midnight Commander 的用户参考；两者共用的按键会横跨两列。

<table>
<thead>
<tr><th>操作</th><th>rse</th><th>mc</th></tr>
</thead>
<tbody>
<tr><td>切换窗格</td><td colspan="2">Tab</td></tr>
<tr><td>将焦点移到某个窗口：左侧地址栏 / 左窗格 / 右侧地址栏 / 右窗格 / 传输窗口（每个窗口的左上角都会显示对应的按键；窗格会根据所显示的内容命名为“本地”或“远程”）</td><td>1 / 2 / 3 / 4 / 5</td><td>—</td></tr>
<tr><td>移动光标</td><td>↑ ↓ / j k, PgUp PgDn, Home End</td><td>↑ ↓, PgUp PgDn, Home End</td></tr>
<tr><td>打开目录</td><td>Enter / l</td><td>Enter</td></tr>
<tr><td>上级目录（光标会停在刚才离开的目录上）</td><td>Backspace / h</td><td>Ctrl+PgUp</td></tr>
<tr><td>标记并下移</td><td>Space / Insert</td><td>Insert / Ctrl+T</td></tr>
<tr><td>清除标记；在地址栏中，返回条目列表</td><td>Esc</td><td>—</td></tr>
<tr><td>全部标记 / 全部取消标记</td><td>a / Ctrl+A</td><td>—</td></tr>
<tr><td>在窗格最后一行按名称过滤（Enter 保留过滤条件，Esc 清除；此时条目仍可滚动）</td><td>/</td><td>—</td></tr>
<tr><td>按名称、大小、时间排序</td><td>s</td><td>—</td></tr>
<tr><td>反转排序顺序</td><td>S</td><td>—</td></tr>
<tr><td>显示或隐藏此服务器上的点文件（<code>hidden_scope</code>：也可在两个窗格中生效）</td><td>.</td><td>Alt+.</td></tr>
<tr><td>转到路径、远程或地址，例如 <code>nas:backup</code>、<code>ftp://me@box/pub</code></td><td>:</td><td>Alt+C</td></tr>
<tr><td>从列表中选择窗格要显示的内容，列表包含本地磁盘和 <code>rclone.conf</code> 中的远程（键入内容可缩小列表范围；没有远程时，会说明如何添加）</td><td>F9 / g</td><td>—</td></tr>
<tr><td>每个窗格所在服务器的<a href="#书签">书签</a></td><td>b</td><td>Ctrl+\</td></tr>
<tr><td>交换窗格</td><td colspan="2">Ctrl+U</td></tr>
<tr><td>重新加载窗格</td><td colspan="2">Ctrl+R</td></tr>
<tr><td>复制到另一窗格</td><td>F5 / c</td><td>F5</td></tr>
<tr><td>移动到另一窗格</td><td>F6 / m</td><td>F6</td></tr>
<tr><td>重命名光标下的条目</td><td>F2 / r</td><td>Shift+F6</td></tr>
<tr><td>新建目录</td><td>F7 / n</td><td>F7</td></tr>
<tr><td>删除</td><td>F8 / Delete</td><td>F8</td></tr>
<tr><td>开启或关闭覆写模式：复制、移动和重命名会替换已有文件而不询问（每次启动时均为关闭状态；顶部会显示一整行红色，即表示已开启）</td><td>O</td><td>—</td></tr>
<tr><td>进入或退出传输队列，最新的任务排在最前；在队列中，按 x 取消，按 r 重试失败的任务或重做已完成的任务，按 R 分块重试（见<a href="#失败与重试">失败与重试</a>），按 c 清除已完成的任务</td><td>Ctrl+T</td><td>Ctrl+X J</td></tr>
<tr><td>在活动窗格下方打开终端，终端以该窗格的目录为当前目录，可在本地或通过 ssh 访问的服务器上使用；在终端中，该快捷键会返回窗格，并将终端折叠为五行；在其中执行 <code>exit</code> 会关闭终端（见<a href="#终端">终端</a>）</td><td colspan="2">Ctrl+O</td></tr>
<tr><td>让活动窗格与其终端保持在同一目录，或停止同步：在任意一处执行 <code>cd</code>，另一处也会随之切换目录（每次启动时均为关闭；开启时 <code>⇅</code> 按钮会亮起）</td><td>Ctrl+S</td><td>—</td></tr>
<tr><td>错误日志（最近 100 条）</td><td>E</td><td>—</td></tr>
<tr><td>设置页面：更改配置文件中的设置（见<a href="#配置">配置</a>）</td><td>F4</td><td>—</td></tr>
<tr><td>帮助</td><td>?</td><td>F1</td></tr>
<tr><td>退出</td><td>F10 / q</td><td>F10</td></tr>
</tbody>
</table>

复制和移动作用于已标记的条目；如果没有标记任何条目，则作用于光标下的条目。目标位置是另一窗格的目录。

启用中文或日文输入法时，标点键仍然可以正常使用：`？`、`：`、`／`（或 `、`）和 `。` 分别相当于 `?`、`:`、`/` 和 `.`。

### Vi 模式

Vi 模式让 rse 使用 vifm 的按键：包括 `dd` 和 `Ctrl+W x` 这样的按键序列、按键前的计数、`:` 命令以及 `/` 搜索。可以在设置页面（F4，`Keys`）中开启，开启后立即生效，也可以在配置文件中开启：

```toml
[ui]
key_mode = "vi"
```

在输入按键序列或计数时，已输入的内容会显示在消息行；按 Esc 会放弃这些输入，同时清除标记，与 vifm 一样。按 `:` 或 `/` 会在消息行的位置打开输入行，按 Enter 执行，按 Esc 或在空行上按 Backspace 会退出输入。F 键在 Vi 模式中同样可用，底部提示行、帮助屏幕（`:help`、F1）和各个窗口都会显示 Vi 模式的按键。

<table>
<thead>
<tr><th>操作</th><th>Vi 模式</th></tr>
</thead>
<tbody>
<tr><td>切换窗格；切换到左侧或右侧窗格</td><td>Tab / Space / Ctrl+W w; Ctrl+W h, Ctrl+W l</td></tr>
<tr><td>移动光标；先输入计数时，会移动对应数量的条目，或跳到该条目，例如 <code>5j</code>、<code>5G</code>、<code>5gg</code>、<code>:5</code></td><td>j k / ↑ ↓, Ctrl+F Ctrl+B / PgDn PgUp, gg G / Home End</td></tr>
<tr><td>打开目录；返回上级目录</td><td>l / Enter; h / Backspace</td></tr>
<tr><td>标记或取消标记光标所在条目</td><td>t</td></tr>
<tr><td>标记光标所在条目；标记所有条目</td><td>:select; :%select</td></tr>
<tr><td>放弃已输入、尚未完成的按键序列或计数，并清除标记</td><td>Esc</td></tr>
<tr><td>按名称筛选，作用与默认模式中的 <code>/</code> 相同</td><td>=</td></tr>
<tr><td>跳到名称中包含所输入文本的下一个条目，可向前或向后（区分大小写，与 vifm 的默认行为一致；文本是普通文本，不是正则表达式）；跳到下一个或上一个匹配项，带计数时跳到第三个匹配项，例如 <code>3n</code></td><td>/ ?; n N</td></tr>
<tr><td>按名称、大小、时间排序；反转顺序</td><td>s, :sort; S</td></tr>
<tr><td>点文件：切换、显示、隐藏</td><td>za, zo, zm</td></tr>
<tr><td>前往目录：可相对于窗格当前目录（<code>:cd ..</code>、<code>:cd photos</code>），也可使用绝对路径、<code>~/…</code>、<code>remote:path</code> 或 <code>sftp://me@box</code> 这样的地址；后面不跟参数时回到主目录</td><td>:cd</td></tr>
<tr><td>从本地磁盘和远程中选择窗格显示的内容</td><td>F9</td></tr>
<tr><td><a href="#书签">书签</a>：打开菜单；把窗格地址加入书签；移除书签</td><td>:bmarks; :bmark; :delbmarks</td></tr>
<tr><td>交换窗格</td><td>Ctrl+W x</td></tr>
<tr><td>重新加载窗格</td><td>Ctrl+L</td></tr>
<tr><td>复制、移动到另一个窗格</td><td>:copy, :move (F5, F6)</td></tr>
<tr><td>重命名光标所在条目，可打开对话框或直接使用给出的名称</td><td>cw, :rename, :rename NAME (F2)</td></tr>
<tr><td>新建目录，可打开对话框或直接使用给出的名称</td><td>:mkdir, :mkdir NAME (F7)</td></tr>
<tr><td>删除，删除前会要求确认</td><td>dd / DD, :delete (F8, Delete)</td></tr>
<tr><td>开启或关闭覆写模式</td><td>O</td></tr>
<tr><td>进入或离开传输队列（队列中的按键与默认模式相同）</td><td>Ctrl+T</td></tr>
<tr><td>在活动窗格下方打开终端；在终端中返回窗格</td><td>:shell, F3</td></tr>
<tr><td>让窗格与其终端保持在同一目录，或停止同步</td><td>Ctrl+S</td></tr>
<tr><td>错误日志；设置页面</td><td>E; F4</td></tr>
<tr><td>帮助</td><td>:help, F1</td></tr>
<tr><td>退出</td><td>:quit / :qall / ZZ / ZQ, F10</td></tr>
</tbody>
</table>

命令可以按 vifm 允许的范围缩写：`:co` 代表 `:copy`，`:m` 代表 `:move`，`:d` 代表 `:delete`，`:sor` 代表 `:sort`，`:sh` 代表 `:shell`，`:h` 代表 `:help`，`:q` 代表 `:quit`。按下 Ctrl+W 后，第二个键也可以带 Ctrl（`Ctrl+W Ctrl+X`）。rse 自己的按键（F9、O、Ctrl+T、Ctrl+S、E、F3、F4、s、S）都是 vifm 未绑定的。vifm 有而 rse 没有对应功能的部分没有实现：可视模式、复制与粘贴（`yy`、`p`）、寄存器、标记（`m`）、书签标签、撤销、标签页、`:cd -`、`:%select` 之外的范围，以及用 `:copy` 或 `:move` 指定单独路径。rse 与 vifm 的不同在于同一操作在 rse 中的含义。`dd` 会要求确认后永久删除，与 vifm 中的 `DD` 一样，因为 rse 没有回收站。配置文件中的 `[keys]` 只改变默认模式的按键。

### 鼠标

鼠标支持默认开启（`[ui] mouse = true`）。每个鼠标操作也都有对应的按键。

| 操作 | 效果 |
|--------|--------|
| 单击 | 把光标移到该处，清除标记，聚焦该窗格 |
| Ctrl+单击或右键 | 标记或取消标记，保留其他标记 |
| Alt+单击或 Shift+单击 | 标记从光标到该处的所有条目，保留其他标记 |
| 双击 | 打开目录；在 `..` 上则返回上级；双击文件则把它复制到另一个窗格，只在那里有同名文件时询问 |
| 滚轮 | 滚动指针下的窗格（焦点和光标不变） |
| 在传输窗口、远程选择框或设置页上滚动滚轮 | 光标随窗格内容移动，窗格向下滚动时，光标向上移动 |
| 拖动滚动条的滑块 / 单击它的轨道 | 滚动该窗格：滑块跟随指针 / 跳到该位置（焦点、光标和标记不变） |
| 单击滚动条两端的 ▴ / ▾ | 把该窗格向上 / 向下滚动一行 |
| 单击列标题（名称、大小、修改日期） | 按该列排序；再次单击则按相反方向排序 |
| 单击窗格空白处 | 清除标记，聚焦该窗格 |
| 单击地址栏 | 编辑地址 |
| 单击地址左侧的 ☆ / ★ | 收藏地址 / 取消收藏 |
| 右键单击或长按它 | 打开书签菜单，光标在该窗格那一半 |
| 单击地址右侧的 ↻ / > 按钮 | 重新加载该窗格 / 跳转到编辑后的地址 |
| 单击无法连接的服务器错误提示下方的主机 / 它旁边的 ↻ / > 按钮 | 编辑主机 / 重试，或前往编辑后的主机 |
| 单击它左侧的 ⇅ 按钮（窗格有终端时才会出现） | 让窗格及其终端保持在同一目录，或停止；按键留在原处 |
| 拖动 | 复制或移动（见下文） |
| 单击队列中的一行 / 它的 ✕ | 选中该任务 / 取消它 |
| 双击队列中的一行 / 重做记录下方的（更多） | 显示或隐藏该任务的详细信息：入队时间和结束时间，以及最近三次重做 / 显示或隐藏更早的重做记录（双击（收起）收起） |
| 单击底部的按键提示 | 执行它 |
| 单击终端 / 在终端上滚动滚轮 | 把按键交给终端 / 往回翻看它的输出 |
| 在终端中的文字上拖动 | 复制它，经由运行 rse 的终端（OSC 52） |

条目无法全部显示的窗格有一个滚动条，位于其右边框内侧的那一列。

拖动：在条目上按下并移动。如果该条目已被标记，就拖动所有已标记的条目，否则只拖动该条目。放到目录上会把条目放进该目录，放到窗格的其他地方则放进该窗格的目录。拖到顶部或底部边缘附近会滚动。Esc 取消。松开时会弹出菜单，提供*复制*、*移动*和*取消*；之后的冲突检查和确认与 F5/F6 相同。设置 `drop_action = "copy"` 可以不弹出菜单直接复制。

注：开启鼠标支持时，在大多数终端中按住 Shift 才能选中文字。在 tmux 中请使用 `set -g mouse on`。在 macOS 上，有些终端会把 Ctrl+单击变成右键（同样会标记），或者弹出自己的菜单；设置 `multi_select_modifier = "alt"` 可以改用 Alt+单击，此时 Ctrl+单击会标记该范围。大多数终端会自行处理 Shift+单击，用于选中文字；如果某个终端将其传给 rse，rse 也会标记该范围。

### 终端

Ctrl+O 会在活动窗格下方打开一个终端，横跨该窗格所占半屏的底部，因此两个窗格可以并排各有一个终端；Ctrl+U（交换窗格）会带着各自的终端一起交换。在本地磁盘上，它是你的登录 shell；在通过系统 ssh 连接的服务器上（见[通过 OpenSSH 使用 sftp](#通过-openssh-使用-sftp)），它通过 rse 已持有的主连接打开，因此无需再次登录。其他远程没有终端。它会在窗格显示的目录中启动，启动时屏幕是干净的。服务器在 shell 启动前打印的内容（横幅、每日消息）会被清除，bash、zsh 和 fish 会把 Ctrl+L 作为第一个输入，从而清除启动文件打印的内容。

终端接收键盘输入时（边框为绿色），所有按键都会发送给 shell，包括 Ctrl+C 和 Esc。按 Ctrl+O 会把键盘输入交还给窗格，再按一次则交回给活动窗格的终端；此时终端保持打开，并折叠为截至光标处的最后五行（其 shell 仍保持完整尺寸）。点击终端会将其展开、把键盘输入交给它，并让其所在窗格成为活动窗格。

窗格和它的终端在绑定之前各自独立行动。在窗格中按 Ctrl+S，或点击 `⇅` 按钮（窗格有终端时，该按钮位于 `↻` 左侧），会为该窗格开启绑定，再次操作则关闭；开启时按钮会亮起（反显），每次启动时均为关闭状态。开启后，终端会先转到窗格所在目录。此后，当窗格转到同一磁盘或服务器上的另一个目录时，终端也会跟随。rse 会先清除输入了一半的命令行，再向 shell 输入一条 `cd`，并在前面加一个空格，以免被大多数 shell 写入历史记录。shell 中有命令运行时（rse 通过 `ps` 判断），`cd` 会等待，命令结束后才输入，因此不会输入到 `vim` 之类的程序中。名称中包含控制字符的目录不会被跟随。

两者绑定时，窗格也会跟随终端。在终端中输入一行内容后，等 shell 回到提示符，rse 会通过同一连接询问 shell 当前所在位置（`/proc/<pid>/cwd`，没有 `/proc` 时使用 `lsof`）；位置发生变化时，窗格会转到那里，因此在终端中执行 `cd` 时，文件列表也会跟着切换。键盘输入仍由终端接收。窗格无法显示的目录（位于其打开的远程根目录之外）会让窗格保持原处。未绑定时，rse 不会询问 shell 的位置。

rse 没有用于关闭终端的按键，因为它一旦占用某个按键，该按键就无法传给终端中的程序。终端会在 shell 结束时关闭，可输入 `exit` 退出。滚轮可以回滚查看终端输出。如果运行的程序需要 Ctrl+O，可以把终端绑定到其他按键（`[keys]` 下的 `terminal = [...]`）。`-T`（`--no-terminal`）会在本次会话中关闭终端，本地和服务器上都不再提供，适用于不应从 rse 打开 shell 的情况。

### 冲突、移动与取消

- 确认操作时，rse 会在将任务加入队列之前重新列出源端。对话框会列出面板中仍显示、但已从源端消失的条目；这类条目可能已被其他程序删除或重命名。面板也会重新列出该目录。选择 *跳过这些* 会继续处理其余条目，选择 *取消* 则不会将任何任务加入队列。如果没有剩余条目，对话框只会说明哪些条目已经消失。如果重命名涉及的条目已经消失，就不会尝试该重命名。
- 每个任务在开始执行时和失败后都会重新列出源端，因为条目可能在任务等待或运行期间消失。条目已经消失的任务会在队列和错误日志中显示为失败，不会再次尝试，并会弹出对话框询问如何处理：跳过、跳过所有源端条目已经消失的任务，或保留失败状态。保留失败状态会让这个任务以及尚未决定的任务都保持失败状态；重试某个任务时会再次检查其源端。
- 当目标端已有同名条目时，rse 会询问：覆盖、跳过、全部覆盖、全部跳过或取消。默认为跳过，仅大小写不同的名称会被视为相同；许多目标端，例如 macOS 磁盘和云盘，无法区分这类名称。即使某个面板正在显示目标端，rse 也会为这项检查重新列出目标端，因此此后出现在目标端的文件不会未经询问就被覆盖。
- 每个任务在开始执行时以及被重试时，都会重新列出目标端，所以任务等待期间到达的文件也不会被覆盖。列表操作无法看到正在进行的传输，因此，只要有另一个任务正在执行或已排在当前任务之前，并且它会写入、移动或删除同一目录下与其同名、不区分大小写的条目，当前任务也会等待。这样，两个任务绝不会同时写入同一个文件，后一个任务也会看到前一个任务写入的内容。如果任务发现名称已被占用，它不会启动，而会在队列和错误日志中显示为失败，并弹出对话框询问如何处理：覆盖、跳过、对等待同一冲突的所有任务执行相同操作，或取消。取消会让所有尚未决定的任务保持失败状态；重试某个任务时会再次检查。对于将操作加入队列时已选择覆盖的条目，rse 不会再次询问。如果其他程序在最后一次检查之后、传输开始之前将文件放入目标端，该文件仍会被覆盖。
- 重命名会在服务器上而不只是在面板中检查新名称；如果另一个条目已经占用该名称（不区分大小写），重命名就会被拒绝。
- 覆写模式（`O`）会跳过这些检查，复制、移动和重命名会不经询问直接替换目标端已有的内容，不过任务之间仍会像上文所述那样相互等待。每次启动时该模式都处于关闭状态。开启期间，屏幕顶部会显示一行横贯屏幕的红色提示，对此作出说明。复制和移动的确认提示中也会再次说明这一点。
- 在能够覆盖的情况下，覆盖会继续进行：相同的文件会被跳过（按大小和修改时间判断，或在 `checksum = true` 时按校验和判断），传输停止后只完成一半的文件会续传，不同的文件则会被替换。复制目录时，会以这种方式将其合并到已有目录中。
- 在本地磁盘与 sftp 服务器之间，复制或移动会为写入的文件应用源端权限扣除目标端 umask 后的权限，与 `cp` 一样，而被替换的文件则会保留自身的权限。在确认对话框或冲突对话框中勾选 *保留权限*（按空格键或单击），或在拖放后选择 *复制（保留权限）* 或 *移动（保留权限）*，就能改为赋予这些文件源端自身的权限，与 `cp -p` 一样。`keep_permissions = true` 会让该复选框从一开始就处于勾选状态。其他远程，以及通过 rclone 内置的 ssh 连接的 sftp，会沿用目标端的默认设置，也不提供这两项。
- 跨远程移动会先复制，再删除源端。如果中途取消，到目前为止复制好的文件已经从源端消失。目录移动完成后，rse 会删除已清空的源目录。
- 取消或暂停传输会保留当前正在传输的文件已完成的部分，以便重试时从该处继续。rclone 会将其保存在目标旁边，文件名为 `<name>.rse-partial`。rsync 则将其保存在目标旁边的 `.rse-partial/` 目录中。rse 从不会复制这些文件，也不会复制你自己的同名文件和目录。如果放弃这次传输，请将它们删除。无法续传的目标端（S3 和其他云存储，或通过 rclone 内置的 ssh 连接的 sftp）不会留下传输到一半的文件。
- 当在某个服务器内部进行复制，而该服务器没有可用的 rsync 时，复制会由服务器自带的 `cp` 完成，且不显示进度。它先在目标旁边以 `.rse-copy.<number>` 为名写入，完整后再重命名，因此目标端绝不会出现复制到一半的文件。如果复制被取消、暂停或失败，该文件会被移除，重试时会从头开始。它会将链接作为链接复制，保留时间，并按上文所述设置权限。
- 在同一卷内复制文件时，如果该卷支持文件克隆（macOS 上的 APFS，Linux 上的 btrfs 或 XFS），就会直接克隆而不是逐字节复制，因此这类复制会立即完成。

### 失败与重试

- 失败的任务会自动重试，等待 `retry_delay` 秒后再次运行，最多重试 `retries` 次；启用 `retry_backoff` 时，每次等待时间是上一次的两倍（至多五分钟）。等待期间任务以黄色显示，同时显示剩余时间，按 `x` 可以取消，按 `r` 可以立即运行；每次重试都会记录到错误日志（`E`）中。如果目标中已经存在与该任务同名的条目，该任务不会重试，因为这属于冲突，会按上述方式询问。源中条目已经消失的任务也不会重试，同样会按上述方式询问。检查源或目标时的失败，例如列目录超时，会像其他失败一样重试，任务会保留失败时的错误。
- 用尽所有重试后仍然失败的任务会显示为红色，传输窗口顶部的失败数量也会变红，窗口未获得焦点时边框同样为红色。对话框会列出失败的任务及其错误，并询问要如何处理：
  - **立即重试**会马上重新运行这些任务。如果目标支持续传已停止的文件（本地磁盘、通过系统 ssh 连接的 sftp 服务器、rsync），重试会从部分文件继续。
  - **分块重试**会将每个大于 `chunk_size` MiB 的文件分块发送，每一块在失败时单独重发（重试次数由 `retries` 决定，等待方式与普通任务相同），所有块到达后由目标把文件组装起来。当其中一个任务由 rclone 执行，且目标支持此功能时，rse 会提供这个选项：支持分段上传的对象存储（S3 及其同类服务、B2、Azure Blob、Oracle Object Storage），由 rclone 按其 `rclone.conf` 中远程自身的 `chunk_size` 切分文件（S3 上为 5 MiB；对于需要超过 10,000 个块的文件，该值会更大），以及 SMB 和 Azure Files，它们按每个块的位置写入，块大小为 `chunk_size`。对话框中的其他任务会按原方式重试。分块复制失败时会放弃已发送的块，因此目标中永远不会留下文件的一部分。
  - **稍后**（或按 Esc）会让它们保持失败状态留在传输窗口中，在那里按 `r` 重试光标下的任务，按 `R` 分块重试。
- 对话框打开期间失败的任务也会加入其中。设置 `chunked_retry = true` 后，目标支持分块的任务在自动重试时也会分块进行。

### 响应缓慢与无响应的服务器

- 目录加载时，`..` 始终排在顶部，可以直接返回上级，无需等待。
- 本次会话中之前列出的目录会立即显示当时的列表，并在下方显示其时间，同时在后台刷新；在标记条目、拖动条目或对话框打开期间，列表行不会变化，操作完成后再刷新。如果刷新失败，之前列出的内容会保留；按 Ctrl+R 可以显示错误。
- 如果 15 秒内未建立连接或 60 秒内没有收到数据，列目录会放弃；超过 5 秒后，窗格会显示已经等待了多久。
- sftp 服务器不再响应时，其上的窗格会给出提示，例如 `no answer, retry 2/3, 9 s left`；该提示显示 ssh 的 keepalive 计数，直到 ssh 最终放弃。

## 哪个程序做哪件事

sftp 和通过它工作的 rclone 有两个会拖慢速度的习惯，这套路由正是为了避免这两个习惯而设置的：

- **每个文件都要一次往返**：rclone 在执行删除时，以及在合并前进行比较时，都会为每个文件发一个请求并等待服务器应答（同时处理几个，每个连接一个），因此，一棵包含许多小文件的目录树，其往返次数大致与文件数一样多。
- **下载后再上传**：sftp 没有复制功能，因此 rclone 在同一台服务器内部复制文件时，只能先把文件下载到本机，再上传回去。

在两台服务器之间，rclone 同样有第一个习惯，即每个文件都要单独下载和上传一次。这种情况下，rse 则把两台服务器的 rsync 对接起来。其中一台服务器的 rsync 启动传输，以 `cat` 作为远端 shell；它写出的内容经由本机到达另一台服务器的 `rsync --server`，再传回来。数据仍要经过本机，整个任务共用一条流，两台服务器之间也不需要能互相访问。目标服务器的 rsync 为 3.1 或更高版本时执行拉取，否则由源服务器的 rsync 发送。另一端的 rsync 只会收到每个 rsync 都认识的少数几个选项，因此它可能是 openrsync、macOS 自带的 `rsync`，或低于 3.1 的 rsync。本地磁盘与带有这类 rsync 的服务器也以同样的方式对接，由本地 rsync 发起传输。

因此，只要存放文件的机器能自行完成这项工作，就由它自己执行一条命令（`rm -rf`、`mv`、`cp` 或它自己的 rsync），而不是为每个文件发一个请求，数据也始终不会离开服务器。每项任务都交给这张表中第一个能完成它的程序。“服务器”指通过系统 ssh 访问的 sftp 服务器（参见 [通过 OpenSSH 访问 SFTP](#通过-openssh-使用-sftp)）；rse 会向它询问一次，确认它是否有 `sh` 和可用的 rsync。“未占用的名称”是指尚未有任何内容的目标；移动到已有内容所在的位置，或覆盖模式下的移动，都会改为合并。

| 任务 | 位置 | 执行程序 |
|---|---|---|
| 复制、移动 | 本地磁盘与具备 rsync 3.1 或更高版本的服务器之间，且本地 rsync 也为 3.1 或更高版本 | rsync，通过服务器登录执行 |
| 复制、移动 | 本地磁盘与具备 `sh` 和另一种 rsync（macOS 上的 openrsync，或低于 3.1 的 rsync）的服务器之间，且本地 rsync 为 3.1 或更高版本 | 本地 rsync，通过服务器登录与服务器上的 rsync 通信 |
| 复制、移动 | 两台都具备 `sh` 和 rsync 的服务器之间，其中一台的 rsync 为 3.1 或更高版本 | 该服务器的 rsync，通过本机与另一台服务器的 rsync 通信 |
| 复制 | 具备 rsync 3.1 或更高版本的服务器内部 | 该服务器的 rsync；不会有任何内容离开服务器 |
| 移动到已有内容所在的位置 | 具备 rsync 3.1 或更高版本的服务器内部 | 该服务器的 rsync |
| 删除 | 在本地磁盘或具备 `sh` 的服务器上 | 该机器的 `rm -rf`，一条命令 |
| 移动到未占用的名称 | 本地磁盘内，或具备 `sh` 的服务器内 | 该机器的 `mv`，一条命令 |
| 复制到未占用的名称 | 具备 `sh` 但没有可用 rsync 的服务器内 | 该服务器的 `cp`，不显示进度 |
| 复制、移动到已有内容所在的位置 | 具备 `sh` 但没有可用 rsync 的服务器内 | rclone，逐个文件比较；它复制的每个文件都由该服务器的 `cp` 完成复制 |
| 删除 | 没有 `sh` 的服务器上（仅限 sftp 的账户） | rse 自己的 sftp，最多同时有 64 个请求在进行中 |
| 重命名、新建目录 | 任何位置 | rclone，一个请求：在本地磁盘和任何 sftp 服务器上，无论目录多大，都是一次重命名或一次 mkdir |
| 其他任务 | 本地磁盘内的复制、其他远端、两台服务器中一台没有 rsync 或两台都没有 rsync 3.1 或更高版本、使用 rclone 内置 ssh 的服务器、没有 `sh` 的服务器（删除除外） | rclone |

在 `[jobs]` 下将 `engine` 设为 `"rclone"` 时，所有任务都由 rclone 执行；该机器上的 `rm`、`mv`、`cp` 以及 rse 自己的 sftp 都不会被使用。屏幕底部的一行会显示负责在两个窗格之间执行复制的程序名称；名称发生变化时，该名称会闪烁三次。

登录服务器的方式决定了哪些行可以适用。通过 rclone 内置 ssh 连接的服务器，对任何任务都归入“其他任务”，因此，在它内部复制文件时，文件会被下载后再上传，而删除则是每个文件一次往返。对于 sftp 服务器，rse 会使用系统 ssh，除非存在[回退到 rclone 内置 ssh 的原因之一](#回退到-rclone-内置的-ssh)。

## 配置

每个配置项的值取自下面有它的最高一层：

```text
the defaults  <  your config.toml  <  the environment (RSE_...)  <  --set on the command line
```

- **你的文件**：`~/.config/rse/config.toml`（或 `$XDG_CONFIG_HOME/rse/config.toml`，或 `--config <PATH>`）。这个文件是可选的，只写要改的配置项就行。未知的配置项和类型不对的值会报错，并给出文件、行和列，所以拼写错误不会被忽略。
- **环境变量**：`RSE_` 加上键名，大写、点换成下划线，例如 `RSE_JOBS_MAX_CONCURRENT=4`、`RSE_UI_MOUSE=false`；列表用逗号分隔：`RSE_KEYS_COPY=F5,c`。
- **命令行**：`--set KEY=VALUE`（或 `-c`），可以给多次，只对这次运行有效：`rse -c ui.show_hidden=true -c jobs.engine=rclone`。

环境变量或命令行里的值不符合它的配置项时会报错，并说明是哪个环境变量，或者是命令行上的。

设置页面（F4）列出所有配置项（包括 `[keys]`）和你的文件给它们的值，可以直接在上面修改：开关类和只有几个取值的配置项，值的两侧各有一个箭头，按左右方向键或单击箭头换到前一个或后一个值（空格也换到后一个），按 Enter 或单击该配置项则展开它的取值列表供选择；其余配置项按 Enter 或单击进入编辑，按键写成用空格隔开的按键名（`F5 c`）。Del 把配置项从文件里删掉，即恢复默认值。每次修改都立即写入你的文件，文件的其余部分（包括注释）保持原样；不符合配置项的值不会写入。`ui.show_hidden`、`ui.hidden_scope`、`ui.mouse`、`ui.multi_select_modifier`、`ui.drop_action`、`ui.language`、`ui.key_mode`、`jobs.max_concurrent`、重试的各项设置（`jobs.retries`、`jobs.retry_delay`、`jobs.retry_backoff`、`jobs.chunked_retry`、`jobs.chunk_size`）和按键立即生效，其余配置项下次启动时生效。环境变量或 `--set` 为本次运行设置了某个配置项时，页面会在文件的值旁边显示那个值。

配置项和它们的默认值，和 [`src/defaults.toml`](../src/defaults.toml) 里的一样，再加上 `[keys]`（每个动作的默认按键在帮助界面 `?` 里）：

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

界面打开期间，rclone 自己的日志写入 `~/.cache/rse/rclone.log`（macOS 上是 `~/Library/Caches/rse/`）。没完成的任务保存在 `~/.local/state/rse/queue.json`（或 `$XDG_STATE_HOME/rse/queue.json`），只有你自己能读；按地址打开的服务器保存时不带密码，重新打开这台服务器时任务会拿回密码。

## 语言

rse 支持英文和简体中文：`[ui]` 里的 `language` 选择其一，`auto`（默认）像 gettext 一样跟随系统语言（`LANGUAGE`、`LC_ALL`、`LC_MESSAGES`、`LANG`），macOS 上也一样；这几个变量都没有设置时，使用系统的语言（macOS 上是系统设置里的语言）。范围包括界面、`rse --help` 及其报错，以及启动时的报错和提示；配置里的设置对 `--help` 同样生效。glibc 有对应翻译时（Linux），"No such file or directory" 这类系统错误也会跟随。rclone、ssh 和读取配置的部分输出的内容保持英文，日志文件也是。

手册 `man rse` 也有这两种语言（见[手册](#手册)）。

文本保存在 [Fluent](https://projectfluent.org) 文件 `locales/en/rse.ftl` 和 `locales/zh-CN/rse.ftl` 中，编译进二进制文件。

## 通过 OpenSSH 使用 SFTP

rse 默认通过系统的 `ssh` 连接 sftp 服务器，因此 `~/.ssh/config` 中的所有设置都会生效（主机别名、ProxyJump、密钥等）。首次使用某个服务器前，rse 会登录一次并保持这条 OpenSSH master 连接打开，rclone 建立的所有连接都经由它。因此，服务器每个会话只会看到一次登录，而不是 rclone 的每个并发连接都登录一次，这样 fail2ban 之类的工具就不会封禁你。rse 的连接在静默 15 秒后发送 keepalive，连续 3 次未收到回应后放弃，除非 `~/.ssh/config` 设置了 `ServerAliveInterval`。同一服务器上同一账号的每个远端或地址共享这个连接。rse 退出时连接关闭，否则在最后一次使用 15 分钟后结束。由你自己的 `ControlMaster`、`ControlPath` 和 `ControlPersist` 建立的 master 连接按 `ControlPersist` 指定的时长保持，rse 退出后也是如此。使用不同设置访问同一账号的远端（例如设置了自己的 `known_hosts_file`）会获得各自的连接。无论 `~/.ssh/config` 如何设置，这些连接都不转发 agent、X11 或端口，也不运行本地或远程命令，OpenSSH 自带的 sftp 同样如此；只有[终端](#终端)会在服务器上运行一条命令，也就是你的登录 shell，并且同样不转发任何内容。

这一机制适用于 `sftp://` 和 `me@box:` 地址、`:sftp,…` 连接字符串，以及 `rclone.conf` 中的 sftp 远端。通过另一个远端访问的 sftp 远端（例如在其上叠加 `crypt`、`alias` 或 `union`）由 rclone 自己使用内置 ssh 打开，rclone 一向如此。如果要让它在这里也使用 OpenSSH，需要给那个 sftp 远端单独添加一行 `ssh = …`。远端的 `host`、`user`、`port`、`key_file`、`pubkey_file` 和 `known_hosts_file` 会转换为 ssh 选项，它指定的算法（`ciphers`、`key_exchange`、`macs`、`host_key_algorithms`）也是如此。带有自己的 `ssh = …` 行的远端保持原样。以 `-` 开头的 `host` 或 `user` 会使用 rclone 的内置 ssh，因为系统 `ssh` 会把这个值当作选项。带有只有内置 ssh 支持的选项的远端也是如此，例如 `use_insecure_cipher` 或代理，不过它仍会像 ssh 那样对照 `known_hosts` 检查主机密钥。保存在 `rclone.conf` 本身的密钥（`key_pem`）会被放入 rse 自己的 `ssh-agent`，从内存传入，绝不写入文件；该 agent 只供那个远端的 ssh 使用，并随 rse 退出而结束；它的口令会像密钥文件的口令一样被询问。同样保存在 `rclone.conf` 中的证书（`pubkey`）会写入本次会话的一个文件，再交给 ssh。ssh 只会用固定主机密钥（`host_keys`）中的这些密钥进行核对，不会询问；如果服务器提供其他密钥，就会被拒绝。启用 `pin_host_key` 后，对于尚未固定密钥的算法，服务器的密钥会像新服务器一样被询问；一旦接受，就会按 rclone 的做法加入 `rclone.conf` 中该远端的 `host_keys`（对于连接字符串，只对本次会话有效）。与 rclone 一样，设置了 `known_hosts_file` 的远端会忽略其固定密钥。远端自己的 `known_hosts_file` 就是 ssh 检查的文件；不在其中的服务器会按下文所述进行询问，而 rclone 本身会拒绝这样的服务器。

登录时可能需要密码、密钥口令或一次性验证码。保存在 `rclone.conf` 中的密码（`pass`）或密钥口令（`key_file_pass`）会直接交给 ssh，无需询问；ssh 缺少密码或口令时，会在对话框中询问，提示如 `me@box's password:`；其他内容则在登录终端中询问（见下文）。不是由 `rclone obscure` 生成的 `pass` 或 `key_file_pass`（比如以明文写入）不会被使用。rse 会改为询问，对话框下方的窗口会说明原因；当服务器拒绝 `pass`，或 `key_file_pass` 无法解锁密钥时，也会这样显示。这需要 OpenSSH 8.4 或更新版本（用 `ssh -V` 查看）；版本更旧时，需要密码的远端使用 rclone 的内置 ssh。来自 `rclone.conf` 的密码和密钥口令，以及记住的密码，只用于回答 ssh 针对该账号或该远端 `key_file` 提出的问题。跳板机的提问，或服务器索要密钥口令的提问，都会交给你回答，你在那里输入的内容不会被记住。登录若在两分钟内没有任何进展（你回答问题所用的时间不计），就会被放弃。

### 记住密码

密码对话框有一个 **记住密码** 复选框（按 Tab 键或单击可切换）。勾选它并成功登录后，rse 会把密码保存在 `~/.ssh/rse-passwords` 中，在该账号下次登录时提供给 ssh，顺序排在 `rclone.conf` 中的任何密码之后。文件每行对应一个账号：

```text
me@box.example.com 3T9PgUymd9w-jZk2CoHnCElf
root@10.0.0.5:2222 dlGK7HGgNL9oJ5cxgg8FeI5Ne_Yjjg
```

账号按 ssh 解析后的结果写入（`ssh -G`），即真实的用户名和主机名而非主机别名，端口不是 22 时带上 `:port`。密码采用与 `rclone.conf` 保存密码相同的混淆方式，`rclone reveal` 可以显示它，用 `rclone obscure` 生成的值也可以手动写入。混淆只能防止密码被一眼看到，因此，和 ssh 对待私钥一样，rse 只在该文件仅你自己可读时使用它（`chmod 600`）。其他行，例如 `#` 注释，保持原样。

已经记住密码、rse 却再次询问时，对话框下方的窗口会说明原因，可能是 ssh 拒绝了记住的密码，可能是文件无法使用（例如其他用户可读），也可能是上次保存密码失败。如果 ssh 因其他原因再次询问，窗口会显示 ssh 的提示，例如 `ssh: Permission denied, please try again.` 此时记住新密码会替换被拒绝的密码，不记住则会移除原来的密码。要忘记某个密码，可以删除对应行，或运行：

```bash
rse --forget-password <user>@<host>
```

这些问题也会写入 rclone 日志。

### 登录终端

其他问题，例如一次性验证码、用于登录的链接或新的主机密钥，会为登录打开一个终端。像在任何终端里一样作答即可；登录结束后，该终端会关闭。

按 Esc 或 Ctrl+C 会放弃登录。

登录脚本可以代你回答。可在配置中为每台服务器各指定一个脚本：

```toml
[login_scripts]
"<HOST>" = "<COMMAND>"
```

`<HOST>` 是远端或地址给该服务器指定的名称，或者它在 `~/.ssh/config` 中的 `HostName`。对于 ssh 提出的每个问题（主机密钥除外），rse 都会用 `sh` 运行 `<COMMAND>`：

| 脚本获得 | 脚本返回 |
|-----------------|------------------|
| 问题，作为最后一个参数传入 | 输出的第一行作为答案；空行表示 Enter |
| `RSE_LOGIN_HOST`：传给它的 `<HOST>` | 退出状态为 0；其他状态，或 2 分钟内未结束，都表示没有回答 |
| 不提供输入 | 失败时，在 stderr 上输出最后一行，终端会显示它 |

ssh 就是这样运行 `SSH_ASKPASS` 程序的，因此这类程序可以直接使用。如果脚本失败，或者服务器在得到回答后再次询问同一个问题，这次登录余下的问题会交给你回答。

### 回退到 rclone 内置的 ssh

在以下情况下，会改用 rclone 的内置 ssh（每个连接登录一次，使用 rclone 自己的设置）：

- 没有 `ssh` 程序，或者在 rse 配置的 `[rclone]` 下设置了 `system_ssh = false`；
- 远端需要只有内置 ssh 才能完成的功能，例如代理或 `use_insecure_cipher`，或者在没有 `ssh-agent` 时使用内联密钥（`key_pem`）；
- 通过系统 ssh 登录失败，例如密钥被拒绝。此时内置 ssh 会根据 ssh 的 `known_hosts` 文件检查主机密钥（除非远端设置了 `known_hosts_file`），因此 ssh 从未接受过的服务器会被拒绝，而不是被信任。如果 ssh 配置中设置了 `StrictHostKeyChecking no` 或 `accept-new`，新服务器会像 OpenSSH 那样被放行；如果服务器出现在 ssh 读取的任何文件中，无论 ssh 以什么名称识别它，它都必须提供那里列出的密钥。密钥发生变化时会被拒绝，而 OpenSSH 在 `no` 下会继续，只是关闭密码登录。当 rse 无法判断时（例如文件路径中含有 `%` 标记，或使用了 `KnownHostsCommand`），会进行检查。

通过内置 ssh 连接的服务器会一直使用内置 ssh，直到 rse 退出，但连这种方式也无法连接的服务器除外：再次尝试连接它（按 Ctrl+R、点击 `↻` 或重新打开）时，会先尝试系统 ssh。

原因会写入 rclone 日志。有两种失败会被视为错误，而不是回退的理由：主机密钥与已知密钥不同（内置 ssh 不检查主机密钥），以及问题被取消（内置 ssh 只会再次失败）。对于之前没见过的服务器，会显示其密钥的指纹，并且只有输入 `yes` 才会将其加入 `known_hosts`；ssh 配置中的 `StrictHostKeyChecking` 按设置生效。如果你的 ssh 配置已经设置了 `ControlMaster` 和 `ControlPath`，rse 会沿用这些设置；否则它的套接字会放在 `$XDG_RUNTIME_DIR/rse` 中，其他用户无法在该目录中创建任何内容；在没有该目录的系统（例如 macOS）上，则放在 `/tmp/rse-<uid>` 中。如果该目录无法使用，例如因为它已被其他用户先创建，sftp 会像上面那样使用 rclone 的内置 ssh，仍会检查主机密钥，rse 会在启动时说明原因。使用 `--rcd` 时以上都不适用。此时，该 rclone 运行在自己的机器上。

## 测试

```bash
cargo test --workspace           # unit, snapshot and integration tests
cargo clippy --workspace --all-targets   # pedantic, unwrap_used and expect_used are errors
cargo fmt --all --check
(cd librse/librclone-rse && go vet ./... && go test ./...)   # rse's own rc calls, built into librclone
```

- 单元测试用模拟后端驱动界面逻辑；屏幕快照由 [insta](https://insta.rs) 保存（有意改动后运行 `cargo insta review`）。
- 屏幕快照用英文生成，其中少数会再以中文重复一份，用来检查宽字符是否对齐。
- rse 各部分如何工作、为何如此设计，见 [docs/design/](../docs/design)。
- 复制有多快、如何测得，见 [docs/performance.md](../docs/zh_CN/performance.md)。
- 集成测试会在本地和内存后端上运行内嵌的 rclone，中途取消传输，并通过私有 `sshd` 浏览 SFTP 远端（未安装 `sshd` 时跳过）。
- `librse/tests/copy.rs` 会中途停止复制，并检查下一次复制能否续传，目标端包括本地磁盘和 sftp 服务器；`tests/resume.rs` 则通过系统 ssh 和私有 `sshd` 做同样的检查。
- `tests/rsync.rs` 通过私有 `sshd` 用 rsync 进行双向复制和移动，也会在两个私有 `sshd` 之间进行，并由任意一台服务器上的 rsync 发起传输；测试会中途停止传输，并检查下一次运行是否只发送缺失的部分（未安装 `sshd` 或 rsync 3.1 及以上版本时跳过）。
- `tests/concurrency.rs` 检查 rclone 调用不会相互阻塞。
- `cargo test` 还会检查两份语言文件定义的消息是否一致，以及每条消息是否都被使用。

窗口边框、窗口之间的箭头、滚动文本框以及设置页面的列表均来自 [lazyui-ratatui](https://github.com/lutianyu2001/lazyui-ratatui)。

## 兼容性

测试环境：

- Ubuntu 24.04.4 LTS（x86_64）
  - Rust 1.99.1
  - Go 1.27.3
  - [rclone](https://rclone.org) v1.75.2
  - [OpenSSH](https://www.openssh.com) 9.6p1
- macOS 15.7.9（Sequoia），Apple Silicon

## 免责声明

This project is not affiliated with, endorsed by, or sponsored by rclone or its maintainers. "rclone" refers to the software developed by Nick Craig-Wood (https://github.com/rclone/rclone) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by rsync or its maintainers. "rsync" refers to the software developed by the rsync project (https://github.com/RsyncProject/rsync) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by lftp or its maintainers. "lftp" refers to the software developed by Alexander V. Lukyanov (https://github.com/lavv17/lftp) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by vifm or its maintainers. "vifm" refers to the software developed by the vifm project (https://github.com/vifm/vifm) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by Midnight Commander or its maintainers. "Midnight Commander" refers to the software developed by the Midnight Commander project (https://github.com/MidnightCommander/mc) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by termscp or its maintainers. "termscp" refers to the software developed by the termscp project (https://github.com/veeso/termscp) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by yazi or its maintainers. "yazi" refers to the software developed by the yazi project (https://github.com/sxyazi/yazi) and is referenced here solely for descriptive purposes.

This project is not affiliated with, endorsed by, or sponsored by far2l or its maintainers. "far2l" refers to the software developed by the far2l project (https://github.com/elfmz/far2l) and is referenced here solely for descriptive purposes.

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

## 作者

Tianyu (Sky) Lu
