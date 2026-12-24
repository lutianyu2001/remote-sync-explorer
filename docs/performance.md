# Performance

<p align="right">
    <strong>English</strong> | <a href="./zh_CN/performance.md">中文</a>
</p>

How fast copies are without rsync: librse's own, which resume, against rclone's own
(`operations/copyfile`, `sync/copy`), which start over. Why the copies are built as they
are is in [history.md](history.md).

All figures are seconds, medians of 3 rounds with the two taking turns. Lower is faster.

## On One Machine

| Copy | librse | rclone |
| --- | --- | --- |
| 2 GiB | 1.466 | 3.579 |
| 2 GiB, 1 GiB of it there from a stopped copy | 1.412 | 3.560 |
| 2 GiB, cloned | 0.002 | 3.593 |
| 5000 files of 4 KiB | 0.302 | 0.415 |
| 5000 files of 4 KiB, cloned | 0.270 | 0.427 |

Cloned files share their blocks on a file system that can do that, such as btrfs; rclone
does not clone on Linux and copies them whole.

## A Server over sftp

Without delay:

| Copy | librse | rclone |
| --- | --- | --- |
| To sftp, 2 GiB | 4.608 | 5.518 |
| To sftp, 2 GiB, 1 GiB of it there from a stopped copy | 4.029 | 5.499 |
| To sftp, 5000 files of 4 KiB | 2.632 | 4.060 |
| From sftp, 2 GiB | 3.822 | 4.051 |
| From sftp, 5000 files of 4 KiB | 2.578 | 3.983 |

With a round trip of 20 ms:

| Copy | librse | rclone |
| --- | --- | --- |
| To sftp, 256 MiB | 3.233 | 3.138 |
| To sftp, 400 files of 4 KiB | 18.547 | 21.934 |
| To sftp, one file of 4 KiB | 0.347 | 0.318 |
| From sftp, 256 MiB | 1.211 | 1.143 |
| From sftp, 400 files of 4 KiB | 6.367 | 13.762 |
| From sftp, one file of 4 KiB | 0.125 | 0.156 |
| From sftp, 1 GiB beside 60 files of 4 KiB | 5.803 | 6.495 |

Downloads of 32 MiB or more run over up to 4 sftp sessions of one login.

Through a real `sshd` 20 ms away, 2 rounds of 256 MiB took 2.2 to 2.3 s down (rclone 2.4
to 2.6 s) and 3.41 s up (rclone 3.31 to 3.44 s).

## Other Protocols

Onto the local disk, with a round trip of 20 ms:

| Copy | librse | rclone |
| --- | --- | --- |
| From FTP, 512 MiB | 1.368 | 1.334 |
| From FTP, 2 GiB | 4.880 | 5.245 |
| From WebDAV, 512 MiB | 0.950 | 0.856 |
| From WebDAV, 2 GiB | 3.345 | 3.318 |
| From S3, 512 MiB | 1.535 | 1.500 |
| From S3, 2 GiB | 6.675 | 6.078 |

Files of `--multi-thread-cutoff` (256 MiB) or more come over `--multi-thread-streams` (4)
connections, as with rclone. In 2 rounds of 400 files of 4 KiB, librse and rclone both
took 6.1 s over FTP and 4.1 s over WebDAV (with packets of 64 KiB, see below).

Onto FTP, WebDAV, S3, SMB and other storage the copy is rclone's own. SMB was not measured.

## How It Was Measured

- Ryzen 9 5950X, btrfs on an Intel Optane drive, Ubuntu 24.04, 2026-12-23 and 2026-12-24,
  with other work running on the machine.
- Both ways in one program, with the built-in rclone v1.75.2 and its default settings.
- The sftp server is OpenSSH 9.6p1's `sftp-server`, started by a script in place of ssh,
  so encryption is not in the figures but for those through `sshd`. A relay adds the delay.
- The FTP, WebDAV and S3 servers are `rclone serve` v1.76.0, all in one separate network
  namespace, where netem adds the delay to packets of 1500 bytes. With loopback's usual
  packets of 64 KiB, a copy by either of the two now and then stalls for a second or more.
- The files hold random bytes.
