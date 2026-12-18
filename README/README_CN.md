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
╭───────╮╭────────────[1] Address─╮╭───╮╭────────╮╭───────────[3] Address─╮╭───╮
│ Local ││ /home/sky/projects     ││ ↻ ││ smb:// ││ nas:backup/2026       ││ ↻ │
╰───────╯╰────────────────────────╯╰───╯╰────────╯╰───────────────────────╯╰───╯
╭────────────────────────────[2] Local─╮╭───────────────────────────[4] Remote─╮
│ Name ▲                           Size││ Name ▲                           Size│
│ ..                                   ││ ..                                   │
│ rse/                            <DIR>││ photos/                         <DIR>│
│*huge.bin                       1.5 GB││ notes.md                       4.1 KB│
│*report-final-v3.pdf            2.4 MB││ report-final-v2.pdf            2.3 MB│
│ very-long-file-n…ing.tar.gz     12 MB││                                      │
│                                      ││                                      │
│ very-long-file-nam…-shortening.tar.gz││ refreshed at 14:03:27 · 1 new        │
╰───────────────────────────[2 marked]─╯╰──────────────────────────────────────╯
╭────────────────────────────────────────────────────────────────[5] Transfers─╮
│ 1 running · 1 queued                                                         │
│   copy huge.bin → nas:backup/2026       ██████░░░░░░  48%    52 MB/s   0:16 ✕│
│   copy report-final-v3.pdf → nas:backup/2026                         queued ✕│
╰──────────────────────────────────────────────────────────────────────────────╯
 F2 Rename  F5 Copy  F6 Move  F8 Delete  F9 Remote  / Filter  ? Help     rclone
 copy 2 items queued
```

两个窗格、底部一排 F 键，以及不少按键本身（Tab、F5 到 F8、Ctrl+U、Ctrl+O、F10），用过 [Midnight Commander](https://midnight-commander.org)（mc）的人都会觉得眼熟。但 rse 并不是照着它做的：最开始设计 rse 的时候，我们压根不知道还有 mc 的存在，后来才偶然得知，果然好的设计心有灵犀。不过按键并不全都一样，[按键](#按键)一节列出了 rse 的按键，并把 mc 的放在旁边。如果你的手指熟悉的是 [vifm](https://vifm.info)，可以换成 [vi 模式](#vi-模式)，它的按键就是 vifm 的（`j` `k`、`gg` `G`、`dd`、`cw`、`:cd`、`/` 搜索，以及 `5j` 这样的计数）。

## 功能特性

- **远程**：浏览本地磁盘和 `rclone.conf` 里的所有远程，不需要往 rclone 配置里额外添加任何东西。
- **按地址打开服务器**：`sftp://`、scp 风格的 `me@box:/path`、`ftp://`、`smb://` 和 `webdav://` 无需在 `rclone.conf` 里配置远程即可打开。
- **文件操作**：复制、移动、删除、重命名、新建目录。移动和删除总会先确认，拖放也一样。覆盖已有文件前会询问，除非开启了覆写模式：加入队列时和每个传输开始前都会检查目标，两个传输也不会同时写同一个文件。窗格列出之后又从源里消失的条目，会在开始任何操作之前列出来。
- **两套键位**：默认是 mc 的 F 键加单个字母，可以在配置文件里修改；也可以换成 vi 模式，兼容 vifm 的按键、`:` 命令和 `/` 搜索。
- **两种传输后端**：本地磁盘和经系统 ssh 连接、装了 `rsync` 的 sftp 服务器之间用 rsync（增量传输，走同一个登录），其余都用 rclone。底栏显示两个窗格之间复制用的后端。在本地磁盘内部、或同一台这样的服务器内部删除，或者移动到一个没被占用的名字，用的是那台机器自己的 `rm -rf` 或 `mv`：一条命令，而不是 rclone 那样每个文件往返一次。不能执行命令的服务器（只允许 sftp 的账号）没有 `rm` 可用：在那里 rse 自己通过 sftp 删除目录，在一个会话里同时让最多 64 个请求在路上，而 rclone 是每条连接发一个、等到答复再发下一个。在同一台这样的服务器内部复制，或者移动到已经有东西的名字上，数据不离开服务器，而 rclone 会把每个文件下载下来再传上去：由服务器自己的 rsync（3.1 或更新）来做，有进度、能续传，合并规则和两台机器之间一样；没有这种 rsync 的服务器，复制到一个没被占用的名字用它自己的 `cp`；合并到已有的东西上时逐个文件比较，有 shell 的服务器上每个要复制的文件同样由它自己的 `cp` 来复制。
- **续传**：停下的文件会从停下的地方接着传。rsync 总是这样；rclone 在目标是本地磁盘或经系统 ssh 连接的 sftp 服务器时也是这样（下载到本地磁盘时，任何远程都能续传）。相同的文件会跳过。
- **传输队列**：多个任务并发执行，显示已传字节、速度和剩余时间，最新的在最上面，可以逐个取消或重试。失败的任务会自动重试，每次等待加倍；仍然失败时传输窗口变红，并询问是立即重传、分块上传由目标合并，还是以后再说。两个窗格显示着任务的两头时（删除只需要它删除的那一头），任务才运行；在窗格里打开别的地方会暂停它，回来后接着跑。没完成的任务会保留到下次启动。如果有不能续传的传输正在跑，离开或退出前会先列出哪些文件要从头重传。
- **鼠标**：单击、双击、滚轮、滚动条，Ctrl+单击或右键标记，Alt+单击标记一段，拖动来复制或移动。
- **通过 OpenSSH 使用 SFTP**：`~/.ssh/config`（ProxyJump、证书、硬件密钥）照常生效，每台服务器只登录一次。
- **终端**：Ctrl+O 在窗格下方打开你的 shell，从窗格所在目录开始：本地磁盘上直接打开，服务器上走同一个 ssh 登录；Ctrl+S（或 `⇅` 按钮）让它和窗格保持在同一个目录，哪一边换目录，另一边都跟着走。
- **语言**：英文和简体中文，跟随系统语言。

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

rse 经手密码、ssh 登录和远端服务器上的文件，所以它的代码做过安全审计。审计是项目维护者自己做的，不是独立第三方的审计：它让人对代码更有把握，但不是保证。审计不是做一次就完，而是反复跑：最近一次的结果和代码一起提交在 [`audit/`](../audit/)，上面的 badge（标题下的 `audit` 汇总所有项）显示每一项对 main 上现在的代码是否仍然有效。每次发版时，CI 重跑结果已经失效的部分（fuzz 每个 target 四小时，Kani 和 Miri 几分钟）。审计的每一项是什么、怎么跑，见 [SECURITY.md](../SECURITY.md)；依赖见 [SUPPLY_CHAIN.md](../SUPPLY_CHAIN.md)。下面的数字来自 2026-11-02 的运行。

| 方面 | 审计了什么 | 范围 |
|---|---|---|
| 威胁模型 | 外来输入或机密进入 rse 的每一处都人工审查过，每个决定都写了下来 | SECURITY.md 里的 23 条决定：密码交给谁、主机密钥（包括退回 rclone 内置 ssh 之后）、服务器能让 ssh 做什么、混进 ssh 的选项、固定的主机密钥、私有 ssh-agent 里的内联密钥、`--rcd` 走明文 http、文件权限、服务器给的文件名和文字怎么显示、覆盖文件、rsync 的命令行、机器自己的 `rm`、`mv` 和 `cp`、续传的文件、保存的队列 |
| `unsafe` 代码 | rse 禁止 `unsafe`，只有点名允许的函数例外；每个有 `unsafe` 的文件都有评审，文件一改就重新评审 | 15 处，每处都是没有安全写法的调用（librclone、`setlocale`、`sigaction`、signal-hook-registry、`pre_exec`），旁边写着为什么是安全的；十位独立评审看过（[`audit/reviews/`](../audit/reviews/)），没有发现未定义行为 |
| AddressSanitizer | 调用 librclone 的集成测试用 AddressSanitizer 构建，运行时检测非法内存访问和泄漏 | 8 个测试程序，没有错误（2026-11-09） |
| 依赖 | 来源、许可证、已知漏洞、作者放弃的和被撤回的 crate（cargo-deny）；每个 crate 都有审计记录（cargo-vet）；从校验过的源码离线构建 | 220 个 crate 审计过：从 Mozilla、Google 和 Bytecode Alliance 导入的审计，加上我们自己的 189 条；没有豁免。漏洞每天重新查 |
| 测试 | 单元测试、界面快照测试和集成测试，包括对私有 `sshd` 的 ssh 登录 | 268 个测试，覆盖 93% 的代码行和 80% 的分支 |
| Miri | 不用进程、socket 和网络的模块的测试，在能发现未定义行为的 Miri 下运行 | 13 个模块的 74 个测试 |
| Fuzz | 给每个读取不可信文本的函数喂随机输入，按 SECURITY.md 里的不变式检查 | 6 个 target（地址、ssh 选项、rsync 的命令行和输出、屏幕上显示的文字、配置文件、密码），每个一小时：每个 target 试了 160 万到 6500 万个输入 |
| Kani 证明 | 在界限以内对所有输入证明的性质 | 鼠标点击定位不会溢出，对所有输入（3 秒，105 MiB）；按键名不会从字符中间切开，最多 7 字节（75 秒，1008 MiB） |
| 发布构建 | `overflow-checks = true` | 整数溢出时 rse 停下，而不是回绕 |

这些说明不了的：

- Rust 排除的是 rse 自己代码里的内存错误，不排除逻辑错误；逻辑错误靠审查和测试去找。
- 默认构建的 128 个 crate 里有 60 个用了 `unsafe` 代码。这些代码靠的是它们的作者和上面的审计，不在 rse 的测试、Miri 和 Kani 的范围内。
- 编译进 rse 的 rclone 是 Go 代码，上面的审计都不覆盖它，只有 `librclone-rse/` 里 rse 自己的 rc 调用有 `go vet` 和 `go test` 检查；Go 下载模块时会按 `librclone-rse/go.sum` 校验。
- Kani 只在界限以内证明，fuzz 只是抽样。没有证明的：混淆密码的解码，以及地址、ssh 选项、连接字符串和配置文件的读取；它们由所有短输入的测试和 fuzz 检查。

## 前置要求

- Linux，或 macOS 13 及以上（Intel 或 Apple Silicon）；不支持 Windows
- Rust ≥1.88
- Go ≥1.26（rclone v1.75 的要求），需在 `PATH` 上，或用环境变量 `GO` 指定
- cgo 需要的 C 工具链（`cc`）；**不**需要 libclang
- 首次构建时能访问 Go 模块代理
- OpenSSH ≥8.4，用于通过系统 `ssh` 询问密码和一次性验证码（可选）
- rsync ≥3.1，用于用 rsync 传输（可选，没有时由 rclone 传输）。macOS 自带的 `rsync` 是 openrsync，rse 不用它，请另装 rsync，例如用 Homebrew

## 安装

### 从 crates.io 安装（推荐）

1. 安装 Rust、Go 和 C 工具链（见[前置要求](#前置要求)）。
2. 安装 `rse`：

   ```bash
   cargo install --locked rse
   ```

首次构建会编译 rclone 和 `librclone-rse/` 里 rse 自己加的部分，需要一分钟以上。因为包含了整个 rclone，二进制文件约 90–115 MB。构建时会用 `librclone.h` 核对手写的绑定，rclone 导出的四个函数一旦变化，构建就会失败；在 glibc 上，rse 手写声明的那个 libintl 函数也会这样核对。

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
| `RSE_RCLONE_VERSION` | 换用其他 rclone 版本构建（默认是 `librclone-rse/go.mod` 固定的 `v1.75.2`）；Go 会下载它 |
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

在 macOS 的两种架构之间不需要别的设置：cgo 会使用 `clang -arch <arch>`。编译到其他 Linux 架构时，cgo 使用 `<arch>-linux-gnu-gcc`（x86 用 `i686`，arm 在后面加上 ABI，例如 `arm-linux-gnueabihf-gcc`），除非用 `CC_<target>` 另行指定，rustc 也需要用同一个编译器作为链接器（`CARGO_TARGET_<TRIPLE>_LINKER`）。musl 目标请用 [`rcd` 特性](#不用-gorcd-特性)：内嵌 rclone 的 rse 在 musl 上无法启动，因为以 C 静态库链接进来的 Go 运行时要从初始化函数的参数里读取命令行参数，而 musl 不传这些参数。两个 macOS 构建可以合并成一个通用二进制文件：

```bash
lipo -create -output rse <x86_64 rse> <arm64 rse>
```

### 不用 Go：`rcd` 特性

这种构建不内置 rclone，而是连接你自己运行的 `rclone rcd`：

```bash
cargo build --release --locked --no-default-features --features rcd
rclone rcd --rc-user <user> --rc-pass <password> &
RCLONE_RC_PASS=<password> rse --rcd http://localhost:5572 --rc-user <user>
```

明文 `http://` 只允许连接本机（`localhost`、`127.0.0.1`、`[::1]`）；其他机器上的 rcd 需要 `https://`（`rclone rcd --rc-cert … --rc-key …`）。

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
    - 左窗格的初始位置，例如 `~/work`
- `RIGHT`
    - 右窗格的初始位置，例如 `nas:backup`。只给一个位置时，远程会在这里（而不是左边）打开
- `--config <PATH>`（默认：`~/.config/rse/config.toml`）
    - remote-sync-explorer 的配置文件
- `-c`、`--set <KEY=VALUE>`
    - 只在这次运行时改一个配置项，例如 `ui.show_hidden=true`；可以给多次（见[配置](#配置)）
- `--bookmarks <FILE>`（默认：`~/.config/rse/bookmarks.toml`）
    - 用这个书签文件代替默认的，见[书签](#书签)
- `--rclone-config <PATH>`
    - rclone 的配置文件
- `--ask-password`
    - 启动前询问 rclone 配置的密码
- `--forget-password <LOGIN>`
    - 忘记为 `LOGIN`（`user@host`）记住的 ssh 密码，然后退出
- `--rcd <URL>`
    - 使用外部的 `rclone rcd`，而不是内置的 rclone（需要 `rcd` 特性）
- `--rc-user <USER>`、`--rc-pass <PASS>`
    - `--rcd` 的用户名和密码；未给出时读取 `RCLONE_RC_USER` 和 `RCLONE_RC_PASS`，这样密码不会出现在 `ps` 里
- `-T, --no-terminal`
    - 关闭[终端](#终端)功能：本地和服务器上都无法打开 shell
- `--version`
    - 显示 remote-sync-explorer 和 rclone 的版本
- `--licenses`
    - 显示 remote-sync-explorer 及其中第三方代码的许可协议
- `--man`
    - 按界面语言输出手册（`man rse`，见[手册](#手册)）
- `-h, --help`
    - 显示帮助

加密的 rclone 配置需要在 rse 启动前提供密码：使用 `--ask-password`，或在启动 rse 的 shell 里导出 `RCLONE_CONFIG_PASS`。

### 入门

1. 运行 `rse`。左窗格显示你的主目录，右窗格显示你的第一个 rclone 远程（没有远程时也是主目录）；`rse ~/work sftp://me@box/srv` 则从这两处开始。
2. 用方向键（或 `j` 和 `k`）移动，Enter 打开目录，Backspace 回到上级目录。Tab 在两个窗格之间切换。
3. 要打开服务器，按 `:` 输入它的地址，例如 `sftp://me@box/srv`（见[位置与地址](#位置与地址)）。要打开 rclone 里的远程，按 F9（或 `g`）：会打开一个列表，里面有本地磁盘和 `rclone.conf` 里的远程；输入文字缩小范围，Enter 打开选中的那个。远程用 `rclone config` 添加；一个都没有时，列表会说明。
4. 用 Space 标记条目，按 F5 把它们复制到另一个窗格显示的目录，F6 则移动过去。没有标记时，复制的是光标所在的条目。传输窗口显示进度，最新的任务在最上面；按 Ctrl+T 进入，可以取消或重试任务。
5. `?` 列出所有按键，`man rse` 是完整的手册（见[手册](#手册)）。F10（或 `q`）退出。

屏幕从上到下：每个窗格上方的地址行；窗格，最后一行显示过滤条件和光标所在条目的完整名称，刷新（Ctrl+R 或 ↻）后几秒显示刷新的时间和变化；打开时的[终端](#终端)（Ctrl+O）；传输窗口；按键提示，最右端反色显示两个窗格之间复制时会用的引擎（`rsync` 或 `rclone`），引擎变化时闪烁三次；最底部的消息行，显示提示消息，几秒后消失（错误留得更久；刚加入队列的任务在这期间结束的，消息换成结果），输入法也在这里显示正在输入的内容。

### 位置与地址

位置可以是本地路径（`~/x`、`/abs`、`relative`），也可以是 rclone 路径（`nas:`、`nas:backup/2026`、`sftp:/absolute/path`）。远程照常用 `rclone config` 管理。

名字按实际内容显示：显示不出来的字符（例如控制字符、零宽空格、会改变文字顺序的方向控制符）显示为 `�`。服务器列出的条目如果名字可能指向目录之外（`..`，或含 `/`），不会显示，消息行会说明跳过了几个。

只给一个位置时，远程或服务器地址会在右窗格打开，左窗格显示启动 rse 时所在的目录：`rse sftp://me@box` 会把当前工作目录放在左边，`box` 放在右边。只给一个本地路径时，它在左边打开。

服务器也可以直接按地址打开，无需在 `rclone.conf` 里配置远程：

| 地址 | 打开方式 |
|---------|-------|
| `sftp://me@box/srv`，或 scp 风格的 `me@box:/srv` | 通过系统 `ssh` 使用 sftp（见[通过 OpenSSH 使用 SFTP](#通过-openssh-使用-sftp)） |
| `ftp://me@box/pub`、`ftps://…` | FTP；`ftps` 是 990 端口上的隐式 TLS |
| `smb://me@nas/share/dir` | SMB；第一个名字是共享名 |
| `webdav://host/path`、`webdavs://…` | 基于 http 或 https 的 WebDAV（也支持 `dav://`、`davs://`） |

端口写在主机名后面（`sftp://me@box:2222/srv`）。sftp 路径是绝对路径；`sftp://me@box/~/docs` 或不写路径表示家目录，scp 风格的 `me@box:docs` 也一样。不写用户名时，FTP 以 `anonymous` 登录。

登录需要密码而地址里没有时，rse 会询问（命令行给出的地址在启动前于终端询问），并把密码保存在内存里直到退出；列目录失败会忘掉它，下次重新询问。`ftp://me:secret@box` 也能用，但密码会留在 shell 历史里。

其他任何 rclone 后端都可以用连接字符串打开，例如 `:s3,provider=AWS,env_auth=true:bucket/path`。含有 `:` 或 `,` 的值用 `'` 或 `"` 括起来，如 `:sftp,ssh='ssh -p 2222 me@box':`。

### 地址栏

每个窗格上方有一行框：协议（`sftp://`、`smb://`、`s3://`……，本地磁盘显示 `Local`）、[书签](#书签)星星、地址栏和一个按钮：`↻` 重新加载窗格（窗格开着[终端](#终端)时，它左边还有一个 `⇅`）。只有地址栏能获得焦点（按键 `1` 或 `3`），旁边的框会随它一起高亮，点击协议框没有反应。路径太长放不下时，地址栏只在 `«` 后显示当前目录，和 Windows Explorer 一样（`« photos`）；编辑时显示完整路径。

在获得焦点的地址栏按 Enter、在窗格里按 `:`，或点击地址栏，都会开始编辑地址：地址栏下方打开一个窗口，有箭头从地址栏指向它，同时地址栏显示 `[Revising]`（终端高度不够放下这个窗口时，直接在地址栏里编辑）。地址太长时输入框会滚动，两端高亮的 `<` 或 `>` 表示那一侧有文字被截断，与 readline 和 nano 相同。地址改动后按钮变成 `>`，点击即跳转（和 Enter 一样；地址未改动时 Enter 会重新加载）。Esc 或点击别处取消。编辑时协议框会跟随输入：输入 `ftp://` 会把它移进协议框，在输入框开头按 Backspace 会把它取回，Ctrl+U 清空输入框和协议。

连不上服务器或登录被拒绝时，窗格显示错误，错误下方是这台服务器的主机，写作 `me@box:2222`（只有设置了账户和端口时才显示它们）。按 Enter 或点击它就可以修改，再按 Enter 或点击 `>` 按钮，在新主机上打开同一个路径；没有改动时，Enter 或 `↻` 按钮会重新连接同一台主机。无论哪种情况，rse 都会重新判断系统 ssh 能不能连上这台服务器，以及能不能用 rsync [执行任务](#哪个程序做哪件事)。按地址打开的服务器，以及 `sftp`、`ftp`、`smb` 远程都可以这样改主机。远程的新主机不会写进 `rclone.conf`：窗格会显示带新主机的远程（`nas,host=box:`），远程的其他设置照旧，包括密码和密钥。自己设置了 `ssh` 命令的远程，主机写在那条命令里，所以这里没有主机可改。

已标记的条目数显示在窗格右下角（`[2 marked]`）。按 Esc 或点击窗格空白处清除标记。

### 书签

地址栏左边的星星表示窗格的地址有没有收藏：收藏了是 `★`，没有是 `☆`。点击它收藏这个地址，或者取消收藏。书签和地址栏一样分左右，在左窗格收藏的列在左窗格的书签里。

按 `b` 打开书签菜单（[vi 模式](#vi-模式)里是 `:bmarks`）。菜单分成两半，各在一个地址栏下面，每一半列出它的窗格当前所在服务器的书签。例如窗格在本地磁盘上时列本地的书签，在 `sftp://me@box` 上时列在那里收藏的。光标一开始在活动窗格那一半，按 Tab 或 ←、→ 换到另一半。Enter 或点击在这一半的窗格里打开书签，Delete 或 `d` 删除，Esc 关闭菜单。

书签立即保存到 `~/.config/rse/bookmarks.toml`，每台服务器一张表（本地磁盘是 `local`，远程是 `nas:` 这样的名字，服务器是带登录名的地址，例如 `sftp://me@box`），表里是 `left` 和 `right` 两个地址列表。密码不会保存。

```toml
[local]
left = ["/home/sky/projects"]

["sftp://me@box"]
right = ["sftp://me@box/srv/www"]
```

`--bookmarks <FILE>` 在这次运行中用另一个文件代替它。这时 rse 只读写 `<FILE>`（收藏第一个书签时创建），默认文件保持原样，这样可以给某个项目单独留一套书签。

### 按键

这里是默认模式的按键，[vi 模式](#vi-模式)用的是 vifm 的按键。默认模式的按键都可以在配置文件里修改。F 键有字母别名，方便没有 F 键的键盘；和 Midnight Commander 一样，Alt 加数字也代表一个 F 键：1 到 9 是 F1 到 F9，0 是 F10，q 是 F11，w 是 F12（配置里绑定了的 Alt 组合键仍按配置起作用）。先按 Esc、一秒内再按数字也一样，只有 vi 模式例外，那里 Esc 之后的数字是计数；Esc 先照常起作用，用来关闭对话框的那一下不算。mc 一列是 Midnight Commander 里做同一件事的按键，供熟悉它的人参考；两者相同的按键横跨两列。

<table>
<thead>
<tr><th>用途</th><th>rse</th><th>mc</th></tr>
</thead>
<tbody>
<tr><td>切换窗格</td><td colspan="2">Tab</td></tr>
<tr><td>聚焦窗口：左地址栏 / 左窗格 / 右地址栏 / 右窗格 / Transfers（按键显示在各窗口的左上角；窗格按显示的内容命名为 Local 或 Remote）</td><td>1 / 2 / 3 / 4 / 5</td><td>—</td></tr>
<tr><td>移动光标</td><td>↑ ↓ / j k、PgUp PgDn、Home End</td><td>↑ ↓、PgUp PgDn、Home End</td></tr>
<tr><td>打开目录</td><td>Enter / l</td><td>Enter</td></tr>
<tr><td>上级目录（光标落在刚离开的目录上）</td><td>Backspace / h</td><td>Ctrl+PgUp</td></tr>
<tr><td>标记并下移</td><td>Space / Insert</td><td>Insert / Ctrl+T</td></tr>
<tr><td>清除标记；在地址栏中则回到条目列表</td><td>Esc</td><td>—</td></tr>
<tr><td>全部标记 / 全部取消</td><td>a / Ctrl+A</td><td>—</td></tr>
<tr><td>按名称过滤，在窗格的最后一行输入（Enter 保留，Esc 清除；过滤时条目照样可以滚动）</td><td>/</td><td>—</td></tr>
<tr><td>按名称、大小、时间排序</td><td>s</td><td>—</td></tr>
<tr><td>反转排序顺序</td><td>S</td><td>—</td></tr>
<tr><td>显示或隐藏当前服务器的点文件（<code>hidden_scope</code> 可改为两个窗格一起）</td><td>.</td><td>Alt+.</td></tr>
<tr><td>跳转到路径、远程或地址，例如 <code>nas:backup</code>、<code>ftp://me@box/pub</code></td><td>:</td><td>Alt+C</td></tr>
<tr><td>从本地磁盘和 <code>rclone.conf</code> 里的远程组成的列表中，选择窗格要显示的内容（输入文字缩小范围；没有远程时会说明怎样添加）</td><td>F9 / g</td><td>—</td></tr>
<tr><td>两个窗格各自所在服务器的<a href="#书签">书签</a></td><td>b</td><td>Ctrl+\</td></tr>
<tr><td>交换窗格</td><td colspan="2">Ctrl+U</td></tr>
<tr><td>重新加载窗格</td><td colspan="2">Ctrl+R</td></tr>
<tr><td>复制到另一个窗格</td><td>F5 / c</td><td>F5</td></tr>
<tr><td>移动到另一个窗格</td><td>F6 / m</td><td>F6</td></tr>
<tr><td>重命名光标所在的条目</td><td>F2 / r</td><td>Shift+F6</td></tr>
<tr><td>新建目录</td><td>F7 / n</td><td>F7</td></tr>
<tr><td>删除</td><td>F8 / Delete</td><td>F8</td></tr>
<tr><td>开关覆写模式：复制、移动和重命名直接覆盖已有文件，不再询问（每次启动时都是关闭的；开启时屏幕顶部有一行红色提示）</td><td>O</td><td>—</td></tr>
<tr><td>进入或离开传输队列（最新的任务在最上面）；在队列里 x 取消，r 重试，R 分块 + 合并重传（见<a href="#失败与重试">失败与重试</a>），c 清除已完成的任务</td><td>Ctrl+T</td><td>Ctrl+X J</td></tr>
<tr><td>在窗格下方打开终端，从窗格所在目录开始（本地或通过 ssh 连接的服务器）；在终端里则回到窗格（见<a href="#终端">终端</a>）</td><td colspan="2">Ctrl+O</td></tr>
<tr><td>让当前窗格和它的终端保持在同一个目录，或者停止：任何一边 <code>cd</code>，另一边跟着走（每次启动时关闭；开启时 <code>⇅</code> 按钮反白）</td><td>Ctrl+S</td><td>—</td></tr>
<tr><td>错误日志（最近 100 条）</td><td>E</td><td>—</td></tr>
<tr><td>设置页面：修改配置文件里的设置（见<a href="#配置">配置</a>）</td><td>F4</td><td>—</td></tr>
<tr><td>帮助</td><td>?</td><td>F1</td></tr>
<tr><td>退出</td><td>F10 / q</td><td>F10</td></tr>
</tbody>
</table>

复制和移动作用于已标记的条目；没有标记时作用于光标所在的条目。目标是另一个窗格的目录。

开着中文或日文输入法时，标点键照样可用：`？`、`：`、`／`（或 `、`）和 `。` 分别当作 `?`、`:`、`/` 和 `.`。

### vi 模式

vi 模式让 rse 使用 vifm 的按键：`dd`、`Ctrl+W x` 这样的按键序列，按键前面的计数，`:` 命令和 `/` 搜索。在设置页面（F4，`键位`）里打开，立即生效；也可以写进配置文件：

```toml
[ui]
key_mode = "vi"
```

为按键序列或计数输入的内容显示在消息行上，按 Esc 会丢掉它，同时清除标记，和 vifm 一样。`:` 和 `/` 在消息行的位置打开一行输入：Enter 执行，Esc 或在空行上按 Backspace 退出。F 键在 vi 模式下照样可用；底部一行、帮助页面（`:help`、F1）和各个窗口显示的都是 vi 模式的按键。

<table>
<thead>
<tr><th>操作</th><th>vi 模式</th></tr>
</thead>
<tbody>
<tr><td>切换窗格；到左边或右边的窗格</td><td>Tab / Space / Ctrl+W w；Ctrl+W h、Ctrl+W l</td></tr>
<tr><td>移动光标；前面加计数则移动那么多项，或者到第几项：<code>5j</code>、<code>5G</code>、<code>5gg</code>、<code>:5</code></td><td>j k / ↑ ↓，Ctrl+F Ctrl+B / PgDn PgUp，gg G / Home End</td></tr>
<tr><td>进入目录；上级目录</td><td>l / Enter；h / Backspace</td></tr>
<tr><td>标记或取消标记光标所在的条目</td><td>t</td></tr>
<tr><td>标记光标所在的条目；标记全部条目</td><td>:select；:%select</td></tr>
<tr><td>丢掉为按键输入的内容，同时清除标记</td><td>Esc</td></tr>
<tr><td>按名称过滤，和默认模式的 <code>/</code> 一样</td><td>=</td></tr>
<tr><td>向下或向上找到下一个名称含所输入文字的条目（区分大小写，和 vifm 的默认设置一样；输入的是普通文字，不是正则表达式）；上次搜索的下一个或上一个匹配，加计数则是第几个：<code>3n</code></td><td>/ ?；n N</td></tr>
<tr><td>按名称、大小、时间排序；反转顺序</td><td>s、:sort；S</td></tr>
<tr><td>点文件：切换、显示、隐藏</td><td>za、zo、zm</td></tr>
<tr><td>前往目录：相对窗格当前目录（<code>:cd ..</code>、<code>:cd photos</code>）、绝对路径、<code>~/…</code>、<code>remote:path</code> 或 <code>sftp://me@box</code> 这样的地址；后面什么都不写则回到主目录</td><td>:cd</td></tr>
<tr><td>从本地磁盘和各个远程中选择窗格显示什么</td><td>F9</td></tr>
<tr><td><a href="#书签">书签</a>：打开菜单；收藏窗格的地址；取消收藏</td><td>:bmarks；:bmark；:delbmarks</td></tr>
<tr><td>交换窗格</td><td>Ctrl+W x</td></tr>
<tr><td>重新加载窗格</td><td>Ctrl+L</td></tr>
<tr><td>复制、移动到另一个窗格</td><td>:copy、:move（F5、F6）</td></tr>
<tr><td>重命名光标所在的条目，在对话框里改，或者直接改成给出的名称</td><td>cw、:rename、:rename 名称（F2）</td></tr>
<tr><td>新建目录，在对话框里输入，或者直接用给出的名称</td><td>:mkdir、:mkdir 名称（F7）</td></tr>
<tr><td>删除，确认之后执行</td><td>dd / DD、:delete（F8、Delete）</td></tr>
<tr><td>打开或关闭覆写模式</td><td>O</td></tr>
<tr><td>进入或离开传输队列（队列里的按键和默认模式相同）</td><td>Ctrl+T</td></tr>
<tr><td>在当前窗格下方打开终端；在终端里则回到窗格</td><td>:shell、F3</td></tr>
<tr><td>让窗格和它的终端保持在同一个目录，或者取消</td><td>Ctrl+S</td></tr>
<tr><td>错误日志；设置页面</td><td>E；F4</td></tr>
<tr><td>帮助</td><td>:help、F1</td></tr>
<tr><td>退出</td><td>:quit / :qall / ZZ / ZQ、F10</td></tr>
</tbody>
</table>

命令可以像在 vifm 里一样缩写：`:co` 即 `:copy`，`:m` 即 `:move`，`:d` 即 `:delete`，`:sor` 即 `:sort`，`:sh` 即 `:shell`，`:h` 即 `:help`，`:q` 即 `:quit`。Ctrl+W 之后的第二个键也可以按住 Ctrl 一起按（`Ctrl+W Ctrl+X`）。rse 自己的按键（F9、O、Ctrl+T、Ctrl+S、E、F3、F4、s、S）都是 vifm 没有占用的。vifm 里有而 rse 没有对应功能的部分没有做：可视模式、复制粘贴（`yy`、`p`）、寄存器、标记（`m`）、书签的标签、撤销、标签页、`:cd -`、`:%select` 以外的范围，以及 `:copy`、`:move` 后面跟目标路径。和 vifm 不同的地方都来自 rse 自己的操作：`dd` 确认后永久删除，相当于 vifm 的 `DD`，因为 rse 没有回收站。配置文件里的 `[keys]` 只修改默认模式的按键。

### 鼠标

鼠标支持默认开启（`[ui] mouse = true`）。每个鼠标操作都有对应的按键。

| 操作 | 效果 |
|--------|--------|
| 单击 | 把光标移到该处，清除标记，聚焦该窗格 |
| Ctrl+单击或右键 | 标记或取消标记，保留其他标记 |
| Alt+单击或 Shift+单击 | 标记从光标到该处的所有条目，保留其他标记 |
| 双击 | 打开目录；在 `..` 上则返回上级 |
| 滚轮 | 滚动指针下的窗格（焦点和光标不变） |
| 在传输窗口、远程选择框或设置页上滚动滚轮 | 光标跟着窗格内容的方向走：窗格往下滚时光标往上移 |
| 拖动滚动条的滑块 / 单击它的轨道 | 滚动该窗格：滑块跟着指针走 / 跳到那里（焦点、光标和标记不变） |
| 单击滚动条两端的 ▴ / ▾ | 把该窗格向上 / 向下滚动一行 |
| 单击列标题（名称、大小、修改日期） | 按该列排序；再点一次则反过来 |
| 单击窗格空白处 | 清除标记，聚焦该窗格 |
| 单击地址栏 | 编辑地址 |
| 单击地址左侧的 ☆ / ★ | 收藏地址 / 取消收藏 |
| 单击地址右侧的 ↻ / > 按钮 | 重新加载该窗格 / 跳转到编辑后的地址 |
| 单击连不上的服务器的错误下方的主机 / 它旁边的 ↻ / > 按钮 | 编辑主机 / 重新连接，或连接编辑后的主机 |
| 单击它左边的 ⇅ 按钮（窗格开着终端时才有） | 让窗格和它的终端保持在同一个目录，或者停止；按键留在原处 |
| 拖动 | 复制或移动（见下文） |
| 单击队列中的一行 / 它的 ✕ | 选中该任务 / 取消它 |
| 单击底部的按键提示 | 执行它 |
| 单击终端 / 在终端上滚动滚轮 | 把按键交给终端 / 往回翻看它的输出 |
| 在终端里拖动选中文字 | 复制它，经由 rse 所在的终端（OSC 52） |

条目放不下的窗格有一个滚动条，在右边框内侧的那一列。

拖动：在条目上按下并移动。如果该条目已被标记，就拖动所有已标记的条目，否则只拖动它。放到目录上会把条目放进该目录，放到窗格的其他地方则放进该窗格的目录。拖到顶部或底部边缘附近会滚动。Esc 取消。松开时会弹出菜单，提供 *Copy here*、*Move here* 和 *Cancel*；之后的冲突检查和确认与 F5/F6 相同。设置 `drop_action = "copy"` 可以不弹菜单直接复制。

注：开启鼠标支持时，在大多数终端里按住 Shift 才能选中文字。在 tmux 里请使用 `set -g mouse on`。在 macOS 上，有些终端会把 Ctrl+单击变成右键（同样会标记），或者弹出自己的菜单；设置 `multi_select_modifier = "alt"` 可以改用 Alt+单击。

### 终端

Ctrl+O 会在窗格下方横跨整个宽度打开一个终端：本地磁盘上是本机你的登录 shell；在通过系统 ssh 连接的服务器上（见[通过 OpenSSH 使用 SFTP](#通过-openssh-使用-sftp)）是那台服务器上你的登录 shell，走 rse 已经建立的主连接，不会再登录一次。其他远程没有终端。它从窗格所在的目录开始，屏幕是干净的：服务器在 shell 之前打印的内容（欢迎横幅、message of the day）会被清掉；bash、zsh 和 fish 会先收到一个 Ctrl+L，清掉它们的启动文件打印的内容。

终端拿着按键时（边框是绿色的），所有按键都交给 shell，Ctrl+C 和 Esc 也一样。Ctrl+O 把按键交还给窗格，在窗格里再按一次则回到终端；这期间终端一直开着。

窗格和它的终端默认各走各的，要你把它们连起来才同步：在窗格里按 Ctrl+S，或单击 `⇅` 按钮（窗格开着终端时，它在 `↻` 左边），为这个窗格开启同步，再按一次关闭；开启时按钮反白，每次启动时都是关闭的。开启时，终端先回到窗格所在的目录。此后，窗格在同一个磁盘或服务器上换到别的目录时，终端会跟着：rse 先清掉 shell 里输入了一半的命令行，再输入一条 `cd`，开头的空格让大多数 shell 不把它记进历史。shell 里有命令在运行时（rse 用 `ps` 询问），`cd` 会等命令结束再输入，所以绝不会打进 `vim` 这样的程序里。名字里有控制字符的目录不会跟过去。

同步开启时，窗格也跟随终端：在终端里敲完一行、shell 回到提示符后，rse 会问 shell 在哪个目录（经由同一条连接读 `/proc/<pid>/cwd`，没有 `/proc` 的系统用 `lsof`），目录变了，窗格就跟过去，所以在终端里 `cd`，上面的文件列表会一起走。按键仍留在终端。窗格显示不了的目录（在打开这个远程时所用的根目录之外）不会跟随，窗格留在原处。同步关闭时，rse 不会去问 shell。

`exit` 或 Ctrl+D 关闭终端；在终端上滚动滚轮可以往回翻看输出。如果你运行的程序要用 Ctrl+O，可以把终端换到别的键（`[keys]` 下的 `terminal = [...]`）。`-T`（`--no-terminal`）在本次运行中关闭终端功能（本地和服务器都关），用于不应从 rse 打开 shell 的场合。

### 冲突、移动与取消

- 确认一个操作后，rse 先重新列出源目录，再加入队列。窗格里还显示着、源里却已经没有的条目（被别的程序删掉或改名了）会列在对话框里，窗格也会重新列出这个目录。选“跳过这些”只做其余的条目，选“取消”什么都不加入队列；一个都不剩时，对话框只列出缺了哪些。要重命名的条目已经不在时，rse 不会去重命名。
- 每个任务开始时和失败之后，都会再列出一次源目录，因为条目可能在任务等待或运行时被删掉。条目已经不在的任务在队列和错误日志里显示为失败，不会自动重试，并弹出对话框询问：跳过、全部跳过（所有源已不存在的任务），或保留为失败（这个任务和还没决定的任务都保持失败，重试其中一个时会再检查一次源）。
- 目标已有同名条目时，rse 会询问：覆盖、跳过、全部覆盖、全部跳过或取消。默认是跳过，且只有大小写不同的名字视为相同（很多目标，例如 macOS 磁盘和网盘，不区分大小写）。检查时总会重新列出目标，即使某个窗格正显示着它，所以之后才出现在那里的文件不会在不询问的情况下被覆盖。
- 每个任务开始时和重试时都会再列出一次目标，所以任务等待期间才出现的文件也不会被覆盖。列出目标时看不到正在进行的传输，所以同一目录中另有任务要写入、移走或删除同名（不区分大小写）的条目，且它正在进行或排在前面时，这个任务会等它结束：两个任务不会同时写同一个文件，后一个也能看到前一个写入的内容。发现名字已被占用的任务不会开始：它在队列和错误日志里显示为失败，并弹出对话框询问：覆盖、跳过，对所有因冲突等待的任务全部覆盖、全部跳过，以及取消（所有还没决定的任务都保持失败，重试其中一个时会再检查一次）。加入队列时已选择覆盖的条目不会再问第二次。在最后一次检查和传输开始之间由别的程序放进目标的文件，仍会被覆盖。
- 重命名时会向服务器核对新名字，而不只是看窗格里的列表；已有别的条目用了这个名字（不区分大小写）时会拒绝。
- 覆写模式（`O`）跳过以上检查：复制、移动和重命名直接覆盖目标中已有的内容，不再询问，但任务之间仍像上面那样互相等待。每次启动时它都是关闭的；开启期间，屏幕顶部有一行红色提示，复制和移动的确认对话框里也会再提醒一次。
- 覆盖时能接着传就接着传：相同的文件跳过（按大小和修改时间判断，设置 `checksum = true` 后按校验和），停下的传输留下的半个文件会续传，不同的文件被替换。复制目录也是这样合并到已有的目录里。
- 在本地磁盘和 sftp 服务器之间复制或移动时，写入的文件得到源文件的权限减去目标的 umask，和 `cp` 一样；被替换的文件保留自己的权限。在确认或冲突对话框里勾选“保留权限”（空格或单击），就改为照搬源文件的权限，和 `cp -p` 一样；设置 `keep_permissions = true` 后默认勾选。其他远程，以及通过 rclone 内置 ssh 连接的 sftp，按目标自己的默认权限，对话框里也没有这个选项。
- 跨远程移动是先复制再删除源文件。中途取消时，已经复制过去的文件在源端已被删除。移动目录后，rse 会删除清空了的源目录。
- 取消或暂停传输会保留正在传的文件已传的部分，重试时从那里接着传：rclone 把它存成目标旁边的 `<名称>.rse-partial`，rsync 存在那里的 `.rse-partial/` 目录里。rse 从不复制它们，也不复制你自己起了这种名字的文件和目录；放弃这次传输的话请自己删掉。不能续传的目标（S3 等云存储，或通过 rclone 内置 ssh 连接的 sftp）不会留下部分文件。
- 服务器没有可用的 rsync、用自己的 `cp` 在内部复制时，没有进度显示，先复制成目标旁边的 `.rse-copy.<数字>`，完整之后才改成目标的名字，所以目标的名字下不会有复制到一半的东西。取消、暂停或失败时它会被删掉，重试从头开始。链接按链接复制，保留时间，权限按上一条处理。
- 在 macOS 上，同一 APFS 卷内复制的文件会被 rclone 克隆，而不是逐字节复制，所以这类复制会立即完成。

### 失败与重试

- 失败的任务会自动再试：等待 `retry_delay` 秒，最多 `retries` 次；开启 `retry_backoff` 时之后每次等待是上一次的两倍（最长 5 分钟）。等待期间它显示为黄色并带倒计时，`x` 取消它，`r` 立即运行；每次重试都记入错误日志（`E`）。目标里已有同名条目的任务不会自动重试，那是冲突，按上面的方式询问。源里已经没有条目的任务也不会自动重试，同样按上面的方式询问。检查源或目标本身失败（例如列目录超时）时，任务保留它自己失败时的错误，和其他失败一样重试。
- 所有重试都失败的任务显示为红色，传输窗口顶部的失败计数是红色的，窗口没有焦点时边框也是红色的。同时弹出对话框，列出失败的任务和各自的错误，询问怎么办：
  - **立即重传**：马上再运行一次。目标能续传时（本地磁盘、经由系统 ssh 的 sftp 服务器、rsync），重试从部分文件接着传。
  - **分块 + 合并重传**：大于 `chunk_size` MiB 的文件分块上传，哪块失败只重传那一块（次数和等待方式同 `retries` 等设置），全部到达后由目标合并成一个文件。只有其中有任务由 rclone 传到支持这种方式的目标时才提供：支持分块上传的对象存储（S3 及兼容服务、B2、Azure Blob、Oracle Object Storage），按 `rclone.conf` 里该远程自己的 `chunk_size` 分块（S3 为 5 MiB，文件需要超过 10,000 块时更大）；SMB 和 Azure Files 把每块写到文件中对应的位置，按 `chunk_size` 分块。对话框里的其他任务照常重试。分块复制失败时会放弃已传的块，所以目标里不会留下半个文件。
  - **以后再说**（或 Esc）：任务留在传输窗口里标为失败，之后在那里按 `r` 重传光标所在的任务，按 `R` 分块重传。
- 对话框开着时又失败的任务会加入这个对话框。设置 `chunked_retry = true` 后，目标支持分块的任务自动重试时也分块进行。

## 哪个程序做哪件事

sftp 以及经由它工作的 rclone 有两个慢的毛病，这套分派就是为了避开它们：

- **每个文件往返一次**：rclone 删除、以及合并前比较时，每个文件发一个请求，等到服务器答复才算完（同时只有几个，每条连接一个），所以一棵有很多小文件的目录树，文件有多少就差不多要往返多少次。
- **下载再上传**：sftp 没有复制操作，所以 rclone 在同一台服务器内部复制文件时，要先把它下载到本机，再传回去。

所以只要存着文件的那台机器自己能做，就让它自己做：用一条命令（`rm -rf`、`mv`、`cp`、它自己的 rsync）代替每个文件一次请求，数据也不离开服务器。每个任务交给下表中第一个能做它的程序。“服务器”指经系统 ssh 连接的 sftp 服务器（见[通过 OpenSSH 使用 SFTP](#通过-openssh-使用-sftp)）；rse 会问它一次有没有 `sh`、有没有能用的 rsync。“空名字”指目标处还没有东西；移动到已有的东西上，或在覆写模式下，则是合并。

| 任务 | 在哪里 | 由谁执行 |
|---|---|---|
| 复制、移动 | 本地磁盘和有 rsync 的服务器之间，且本机 rsync 为 3.1 或更新 | rsync，走服务器的同一个登录 |
| 复制 | 有 rsync 3.1 或更新的服务器内部 | 服务器自己的 rsync，数据不离开服务器 |
| 移动到已有的东西上 | 有 rsync 3.1 或更新的服务器内部 | 服务器自己的 rsync |
| 删除 | 本地磁盘，或有 `sh` 的服务器 | 那台机器的 `rm -rf`，一条命令 |
| 移动到空名字 | 本地磁盘内部，或有 `sh` 的服务器内部 | 那台机器的 `mv`，一条命令 |
| 复制到空名字 | 有 `sh`、没有能用的 rsync 的服务器内部 | 服务器自己的 `cp`，没有进度显示 |
| 复制、移动到已有的东西上 | 有 `sh`、没有能用的 rsync 的服务器内部 | rclone 逐个文件比较；要复制的每个文件由服务器自己的 `cp` 复制 |
| 删除 | 没有 `sh` 的服务器（只允许 sftp 的账号） | rse 自己的 sftp，同时最多 64 个请求在路上 |
| 重命名、新建目录 | 任何地方 | rclone，一次请求：在本地磁盘和任何 sftp 服务器上，都是那里的一次 rename 或 mkdir，和目录多大无关 |
| 其他一切 | 本地磁盘内部的复制、其他远程、两台不同的服务器、走 rclone 内置 ssh 的服务器、没有 `sh` 的服务器（删除除外） | rclone |

在 `[jobs]` 下设置 `engine = "rclone"` 后，所有任务都由 rclone 执行，不再使用那台机器的 `rm`、`mv`、`cp`，也不用 rse 自己的 sftp。屏幕底栏显示两个窗格之间复制用的程序。

服务器怎么登录，决定了上表哪几行能用上：走 rclone 内置 ssh 的服务器，所有任务都落在“其他一切”，所以在它内部复制会下载再上传，删除也是每个文件往返一次。sftp 服务器默认走系统 ssh，除非碰上[退回内置 ssh 的情形](#退回-rclone-内置的-ssh)之一。

## 配置

每个配置项的值取自下面有它的最高一层：

```text
默认值  <  你的 config.toml  <  环境变量（RSE_...）  <  命令行的 --set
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
# mkdir, delete, overwrite_mode, queue, terminal, terminal_sync, focus_left_address,
# focus_left, focus_right_address, focus_right, focus_queue, error_log,
# settings, help, quit, queue_cancel, queue_retry, queue_retry_chunked, queue_clear.
# Keys are written like F5, c, E, Ctrl+U, Alt+x, Space, Enter, PgDn, Delete.
```

界面打开期间，rclone 自己的日志写入 `~/.cache/rse/rclone.log`（macOS 上是 `~/Library/Caches/rse/`）。没完成的任务保存在 `~/.local/state/rse/queue.json`（或 `$XDG_STATE_HOME/rse/queue.json`），只有你自己能读；按地址打开的服务器保存时不带密码，重新打开这台服务器时任务会拿回密码。

## 语言

rse 支持英文和简体中文：`[ui]` 里的 `language` 选择其一，`auto`（默认）像 gettext 一样跟随系统语言（`LANGUAGE`、`LC_ALL`、`LC_MESSAGES`、`LANG`），macOS 上也一样；这几个变量都没有设置时，使用系统的语言（macOS 上是系统设置里的语言）。范围包括界面、`rse --help` 及其报错，以及启动时的报错和提示；配置里的设置对 `--help` 同样生效。glibc 有对应翻译时（Linux），"No such file or directory" 这类系统错误也会跟随。rclone、ssh 和读取配置的部分输出的内容保持英文，日志文件也是。

手册 `man rse` 也有这两种语言（见[手册](#手册)）。

文本保存在 [Fluent](https://projectfluent.org) 文件 `locales/en/rse.ftl` 和 `locales/zh-CN/rse.ftl` 中，编译进二进制文件。

## 通过 OpenSSH 使用 SFTP

rse 默认通过系统的 `ssh` 连接 sftp 服务器，所以 `~/.ssh/config` 里的一切都会生效（主机别名、ProxyJump、密钥……）。第一次使用某台服务器前，它会登录一次并保持这个 OpenSSH 主连接，rclone 建立的所有连接都经由它。因此服务器在一次会话里只看到一次登录，而不是 rclone 的每个并行连接各登录一次，这样 fail2ban 之类的工具就不会封禁你。同一服务器上同一账户的所有远程和地址共用这个连接，rse 退出时关闭，否则在最后一次使用 15 分钟后结束；如果主连接是你自己的 `ControlMaster`、`ControlPath` 和 `ControlPersist` 设置的，它按 `ControlPersist` 保持，rse 退出后也不关闭。同一账户但设置不同的远程（例如各自有 `known_hosts_file`）各用各的连接。不管 `~/.ssh/config` 怎么设置，这些连接都不转发 agent、X11 和端口，也不执行本地或远程命令，和 OpenSSH 自己的 sftp 一样；只有[终端](#终端)会在服务器上执行命令，即你的登录 shell，它同样什么都不转发。

这适用于 `sftp://` 和 `me@box:` 地址、`:sftp,…` 连接字符串，以及 `rclone.conf` 里的 sftp 远程。经由其他远程访问的 sftp 远程（例如套在它上面的 `crypt`、`alias` 或 `union`）照 rclone 一贯的做法由它自己用内置的 ssh 打开；想让这一层也用 OpenSSH，就给那个 sftp 远程配上它自己的 `ssh = …`。远程的 `host`、`user`、`port`、`key_file`、`pubkey_file` 和 `known_hosts_file` 会转成 ssh 选项，它指定的算法（`ciphers`、`key_exchange`、`macs`、`host_key_algorithms`）也一样。自带 `ssh = …` 设置的远程保持原样。以 `-` 开头的 `host` 或 `user` 改用 rclone 内置的 ssh，因为系统 `ssh` 会把它当成选项。设置了只有内置 ssh 才支持的选项（例如 `use_insecure_cipher` 或代理）的远程也改用内置 ssh，仍像 ssh 一样按 `known_hosts` 校验主机密钥。直接写在 `rclone.conf` 里的密钥（`key_pem`）从内存交给 rse 自己起的 `ssh-agent`，从不写进文件；只有这个远程的 ssh 用它，rse 结束时它也结束；它的口令和密钥文件的口令一样询问。直接写在那里的证书（`pubkey`）写成本次会话的一个文件交给 ssh。固定的主机密钥（`host_keys`）由 ssh 只拿这些密钥来校验，不询问，服务器出示别的密钥就拒绝；设置了 `pin_host_key` 时，服务器出示的密钥若所属算法还没有固定的密钥，就像新服务器一样询问，接受后加进这个远程在 `rclone.conf` 里的 `host_keys`，和 rclone 一样（连接字符串只在本次会话内有效）。和 rclone 一样，设置了 `known_hosts_file` 的远程忽略这些固定的密钥。远程自己的 `known_hosts_file` 就是 ssh 校验用的文件；服务器不在其中时会像下文那样询问你，而 rclone 自己会直接拒绝。

登录可能需要密码、密钥口令或一次性验证码。`rclone.conf` 里保存的密码（`pass`）或密钥口令（`key_file_pass`）会直接交给 ssh，不再询问；缺少的密码或口令会在对话框里询问，例如 `me@box's password:`，其他提问则在这次登录的终端里询问（见下文）。不是用 `rclone obscure` 生成的 `pass` 或 `key_file_pass`（例如写成了明文）不会被使用：rse 会改为询问，并在对话框下方的窗口里说明原因；服务器拒绝了 `pass`、或 `key_file_pass` 解不开私钥时也一样。这需要 OpenSSH 8.4 或更新版本（`ssh -V`）；版本更旧时，需要密码的远程会像以前一样使用 rclone 内置的 ssh。`rclone.conf` 里的密码和口令以及记住的密码，只回答 ssh 自己针对该账户或该远程 `key_file` 的提问：跳板机的提问、服务器要求输入密钥口令的提问都会交给你回答，你在那里输入的内容也不会被记住。登录如果两分钟没有进展（不算你作答的时间），会被放弃。

### 记住的密码

密码对话框里有一个 **Remember password** 复选框（Tab 或点击切换）。勾选且登录成功后，rse 会把密码保存在 `~/.ssh/rse-passwords`，并在该账户下次登录时交给 ssh，顺序排在 `rclone.conf` 里的密码之后。文件每行一个账户：

```text
me@box.example.com 3T9PgUymd9w-jZk2CoHnCElf
root@10.0.0.5:2222 dlGK7HGgNL9oJ5cxgg8FeI5Ne_Yjjg
```

账户按 ssh 解析后的结果写入（`ssh -G`）：真实的用户名和主机名而不是主机别名，端口不是 22 时加上 `:port`。密码按 `rclone.conf` 保存密码的方式做了混淆：`rclone reveal` 可以还原，也可以手动写入用 `rclone obscure` 生成的值。混淆只能防止密码被一眼看到，所以和 ssh 对待私钥一样，只有在文件仅你本人可读（`chmod 600`）时 rse 才会使用它。其他行（例如 `#` 注释）保持不动。

已记住密码但 rse 仍然询问时，对话框下方的窗口会说明原因：ssh 拒绝了记住的密码、文件无法使用（例如其他人可读），或者上次保存密码失败。如果 ssh 因为其他原因再次询问，窗口会显示 ssh 的原话，例如 `ssh: Permission denied, please try again.` 此时记住新密码会替换被拒绝的那个，不记住则会删除它。要忘记一个密码，删除它所在的行，或者运行：

```bash
rse --forget-password <user>@<host>
```

这些问题也会写入 rclone 日志。

### 登录终端

其他提问（一次性验证码、要你去网页上登录的链接、新服务器的主机密钥）会为这次登录打开一个终端，你像在任何终端里一样在里面回答。登录结束后它自己关闭。

按 Esc 或 Ctrl+C 放弃这次登录。

也可以让登录脚本替你回答。在配置文件里给每台服务器写一个：

```toml
[login_scripts]
"<HOST>" = "<COMMAND>"
```

`<HOST>` 是远程或地址里写的服务器名，或者它在 `~/.ssh/config` 里的 `HostName`。ssh 每次提问（主机密钥的确认除外），rse 都用 `sh` 运行一次 `<COMMAND>`：

| 脚本得到 | 脚本给出 |
|----------|----------|
| 最后一个参数是 ssh 的提问 | 输出的第一行是回答，空行相当于按 Enter |
| `RSE_LOGIN_HOST` 是配置里对应的 `<HOST>` | 退出状态 0；其他退出状态，或 2 分钟内没有结束，都算没有回答 |
| 标准输入为空 | 失败时 stderr 的最后一行，会显示在终端里 |

这和 ssh 运行 `SSH_ASKPASS` 程序的方式相同，所以现成的这类程序可以直接用。脚本失败，或者服务器在它回答后又问同一个问题时，这次登录剩下的提问都交给你回答。

### 退回 rclone 内置的 SSH

在以下情况下，会改用 rclone 内置的 ssh（每个连接各登录一次，使用 rclone 自己的设置）：

- 没有 `ssh` 程序，或在 rse 配置的 `[rclone]` 下设置了 `system_ssh = false`；
- 远程需要只有内置 ssh 才能做到的东西：代理或 `use_insecure_cipher`，或者没有 `ssh-agent` 时的内联密钥（`key_pem`）；
- 通过系统 ssh 登录失败，例如密钥被拒绝。这时内置 ssh 会用 ssh 的 `known_hosts` 文件检查主机密钥（除非远程设置了 `known_hosts_file`），所以 ssh 从未接受过的服务器会被拒绝，而不是被信任。你的 ssh 配置里 `StrictHostKeyChecking` 为 `no` 或 `accept-new` 时，新服务器像 OpenSSH 那样放行；只要 ssh 读的任何一个文件里、以 ssh 认得的任何名字列着这台服务器，它就必须出示其中记录的密钥。密钥变了一律拒绝（OpenSSH 在 `no` 下会继续，只是关掉密码登录）。rse 判断不了时（文件路径里有 `%`、或设置了 `KnownHostsCommand`）就校验。

改用内置 ssh 的服务器在退出 rse 之前一直用它，除非用内置 ssh 也连不上：再次连接时（Ctrl+R、`↻` 或重新打开），rse 会先尝试系统 ssh。

原因会写入 rclone 日志。有两种失败直接报错，不会退回：主机密钥与已知的不同（内置 ssh 不检查主机密钥），以及取消了询问（内置 ssh 只会再次失败）。没见过的服务器会连同其密钥指纹一起显示给你，只有你输入 `yes` 才会加入 `known_hosts`；你的 ssh 配置里设置的 `StrictHostKeyChecking` 照常生效。如果你的 ssh 配置已经设置了 `ControlMaster` 和 `ControlPath`，rse 会使用它们；否则它的 socket 放在 `$XDG_RUNTIME_DIR/rse`（其他用户无法在里面创建任何东西），没有这个目录的系统（例如 macOS）放在 `/tmp/rse-<uid>`。这个目录无法使用时（例如被其他用户抢先创建），sftp 会像上面那样改用 rclone 内置的 ssh，仍然校验主机密钥，rse 启动时会说明原因。使用 `--rcd` 时以上都不适用：那个 rclone 运行在它自己的机器上。

## 测试

```bash
cargo test                       # unit, snapshot and integration tests
cargo clippy --all-targets       # pedantic, unwrap_used and expect_used are errors
cargo fmt --check
(cd librclone-rse && go vet ./... && go test ./...)   # rse's own rc calls, built into librclone
```

- 单元测试用假的后端驱动界面逻辑；界面快照用 [insta](https://insta.rs) 保存（有意修改后运行 `cargo insta review`）。
- 界面快照用英文拍摄，其中几个用中文重拍，以检查宽字符是否对齐。
- 集成测试在 local 和 memory 后端上运行内置的 rclone，中途取消传输，并通过一个私有的 `sshd` 浏览 sftp 远程（没有安装 `sshd` 时跳过）。
- `tests/resume.rs` 中途停下传输，检查下一次能接着传：从远程到本地磁盘，以及经系统 ssh 到 sftp 服务器。
- `tests/rsync.rs` 通过私有的 `sshd` 用 rsync 双向复制和移动，中途停下传输，检查下一次只传缺的部分（没有安装 `sshd` 或 rsync ≥3.1 时跳过）。
- `tests/concurrency.rs` 检查 rclone 调用之间不会互相阻塞。
- `cargo test` 还会检查两个语言文件定义了相同的消息，且每条消息都被用到。

窗口边框、窗口之间的箭头、可滚动的文本框和设置页面的取值列表来自 [lazyui-ratatui](https://github.com/lutianyu2001/lazyui-ratatui)。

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
