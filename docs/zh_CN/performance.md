# 性能

<p align="right">
    <a href="../performance.md">English</a> | <strong>中文</strong>
</p>

不用 rsync 时，复制有多快：librse 自带的复制支持断点续传，rclone 自带的复制（`operations/copyfile`、`sync/copy`）则会从头开始。这些复制为何这样实现，见 [history.md](../history.md)。

所有数字的单位都是秒，取两者交替进行 3 轮的中位数。数值越低越快。

## 在同一台机器上

| 复制场景 | librse | rclone |
| --- | --- | --- |
| 2 GiB | 1.466 | 3.579 |
| 2 GiB，其中 1 GiB 来自一次中断的复制 | 1.412 | 3.560 |
| 2 GiB，以克隆方式复制 | 0.002 | 3.593 |
| 5000 个 4 KiB 文件 | 0.302 | 0.415 |
| 5000 个 4 KiB 文件，以克隆方式复制 | 0.270 | 0.427 |

在支持的文件系统（例如 btrfs）上，克隆出来的文件与原文件共享数据块；rclone 在 Linux 上不会克隆，而是完整复制。

## 通过 sftp 访问服务器

无延迟：

| 复制场景 | librse | rclone |
| --- | --- | --- |
| 上传到 sftp，2 GiB | 4.608 | 5.518 |
| 上传到 sftp，2 GiB，其中 1 GiB 来自一次中断的复制 | 4.029 | 5.499 |
| 上传到 sftp，5000 个 4 KiB 文件 | 2.632 | 4.060 |
| 从 sftp 下载，2 GiB | 3.822 | 4.051 |
| 从 sftp 下载，5000 个 4 KiB 文件 | 2.578 | 3.983 |

往返延迟为 20 ms 时：

| 复制场景 | librse | rclone |
| --- | --- | --- |
| 上传到 sftp，256 MiB | 3.233 | 3.138 |
| 上传到 sftp，400 个 4 KiB 文件 | 18.547 | 21.934 |
| 上传到 sftp，单个 4 KiB 文件 | 0.347 | 0.318 |
| 从 sftp 下载，256 MiB | 1.211 | 1.143 |
| 从 sftp 下载，400 个 4 KiB 文件 | 6.367 | 13.762 |
| 从 sftp 下载，单个 4 KiB 文件 | 0.125 | 0.156 |
| 从 sftp 下载，1 GiB 和 60 个 4 KiB 文件 | 5.803 | 6.495 |

下载 32 MiB 及以上的文件时，最多同时使用 4 个 sftp 会话，只需登录一次。

经由一个往返延迟为 20 ms 的真实 `sshd`，在 2 轮 256 MiB 的传输中，下载耗时 2.2 至 2.3 s（rclone 为 2.4 至 2.6 s），上传耗时 3.41 s（rclone 为 3.31 至 3.44 s）。

## 其他协议

复制到本地磁盘，往返延迟为 20 ms 时：

| 复制场景 | librse | rclone |
| --- | --- | --- |
| 从 FTP 下载，512 MiB | 1.368 | 1.334 |
| 从 FTP 下载，2 GiB | 4.880 | 5.245 |
| 从 WebDAV 下载，512 MiB | 0.950 | 0.856 |
| 从 WebDAV 下载，2 GiB | 3.345 | 3.318 |
| 从 S3 下载，512 MiB | 1.535 | 1.500 |
| 从 S3 下载，2 GiB | 6.675 | 6.078 |

大小达到 `--multi-thread-cutoff`（256 MiB）的文件会通过 `--multi-thread-streams`（4）个连接传输，这一点与 rclone 相同。在 2 轮 400 个 4 KiB 文件的传输中，librse 和 rclone 通过 FTP 都耗时 6.1 s，通过 WebDAV 都耗时 4.1 s（使用 64 KiB 的数据包，见下文）。

复制到 FTP、WebDAV、S3、SMB 及其他存储时，使用的是 rclone 自带的复制实现。SMB 未作测量。

## 测量方法

- Ryzen 9 5950X，Intel Optane 盘上的 btrfs，Ubuntu 24.04，2026-12-23 和 2026-12-24，机器上同时还有其他任务在运行。
- 两种方式都在同一个程序中运行，其中 rclone 为内置的 v1.75.2，使用默认设置。
- sftp 服务器是 OpenSSH 9.6p1 的 `sftp-server`，由一个代替 ssh 的脚本启动，因此除经由 `sshd` 的测试外，这些数字不包含加密开销。延迟由一个中继引入。
- FTP、WebDAV 和 S3 服务器都是 `rclone serve` v1.76.0，运行在同一个单独的网络命名空间中，由 netem 为 1500 字节的数据包添加延迟。如果使用 loopback 默认的 64 KiB 数据包，librse 和 rclone 都偶尔会有一次复制停顿一秒以上。
- 文件内容为随机字节。
