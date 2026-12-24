# History

Why parts of remote-sync-explorer and librse are built as they are, for when that is in
question. How they work now is in the README and in [design/](design/), and
how fast copies are in [performance.md](performance.md).

## Resumable copies moved from Go to Rust (2026-12-23)

Copies that resume were written in Go, inside the bundled rclone, so only a build with rclone
in it could resume. They are now part of librse (`librse/src/resume/`), and an rclone reached
over HTTP (`rclone rcd --rc-serve`) resumes too. Go keeps what needs rclone's insides: reading
a file of a remote, and sending files in chunks.

The two were measured against each other in one program before the Go code was removed. Seconds,
medians of 5 rounds with the two taking turns, after a round that was not counted:

| Copy | Rust | Go |
| --- | --- | --- |
| On this machine, 2 GiB | 1.503 | 5.187 |
| On this machine, 2 GiB, resumed at 1 GiB | 1.331 | 3.666 |
| On this machine, 2 GiB, cloned | 0.002 | 5.250 |
| On this machine, 5000 files of 4 KiB | 0.302 | 0.480 |
| On this machine, 5000 files of 4 KiB, cloned | 0.272 | 0.472 |
| To sftp, 2 GiB | 4.797 | 5.579 |
| To sftp, 2 GiB, resumed at 1 GiB | 4.143 | 4.138 |
| To sftp, 5000 files of 4 KiB | 2.816 | 4.643 |
| From sftp, 2 GiB | 4.049 | 5.833 |
| From sftp, 5000 files of 4 KiB | 2.653 | 4.186 |
| To sftp 20 ms away, 256 MiB | 3.429 | 3.591 |
| To sftp 20 ms away, 400 files of 4 KiB | 18.963 | 35.479 |
| From sftp 20 ms away, 256 MiB | 3.092 | 3.273 |
| From sftp 20 ms away, 400 files of 4 KiB | 6.367 | 15.997 |

Conditions: Ryzen 9 5950X, btrfs on an Intel Optane drive, rclone v1.75.2, other work running on
the machine. The sftp server was OpenSSH 9.6p1's `sftp-server` started by a script in place of
ssh, so neither encryption nor a network is in these figures; the 20 ms are a round trip added by
a relay. The Go code did not clone files on Linux, so its two cloned rows are full copies.

### One Login for Many Files

sshd allows one connection 10 sessions at once (`MaxSessions`), and past that ssh logs in again
for each. Copying 200 files of 4 KiB to a server and back, 4 at a time, took 9 logins with the Go
code and 16 with the first Rust version, which read and hashed files on the server through rclone;
a server that asks for a password or a code would have asked each time. librse therefore reads a
server's files over sessions of its own and has the server hash in shells kept open for the copy,
one for small files and one for large. That takes 1 login, which `tests/resume.rs` checks.

The kept shells are also what makes small files from a server faster: rclone starts a command on the
server for each file's hash, which was 84% of the time a 4 KiB file took.

### Against rclone's Own Copy (2026-12-24)

rclone's `operations/copyfile` and `sync/copy` do not resume, so librse's copy has to be worth its
place where nothing was stopped, too. Its figures beside rclone's are in [performance.md](performance.md).

Two things came out of the comparison. A file read over one session took 3.090 s for the 256 MiB from
20 ms away, 2.7 times rclone's: ssh holds a session to about 2 MiB under way, and rclone reads a large
file over several. librse now reads one of 32 MiB or more over up to 4 sessions, and no more than 4 for
all the files copied at once, to stay within the 10 of `MaxSessions`. Only reading is shared out. The
partial file is still written from its start to its end, since resuming rests on its being whole up to
there. And uploads were behind by a fixed quarter of a second, spent asking about the parent
directories one after another; they are now asked about together.

### Large Files of Other Protocols (2026-12-24)

What is not on this machine or behind `ssh` is read through rclone. With one connection for each file,
512 MiB took 1.6 to 2.6 times as long as rclone's own copy over FTP and 3.6 times over WebDAV: rclone
reads a file of 256 MiB or more over 4 connections. librse now does the same onto the local disk, by
rclone's own settings for it (`--multi-thread-cutoff`, `--multi-thread-streams`), which leaves it between
7% ahead and 11% behind ([performance.md](performance.md)).

Handing the parts over in order to one writer, as with ssh sessions, was tried first and stayed behind:
a connection waits while the parts of the others are written, or holds its own in memory. So each part
is written at its place, and a copy that stops is cut back to where the file is whole. What came after
that point is fetched again. Parts therefore start at 16 MiB and then take about 2 seconds each, so that
a slow connection loses little and a fast one is not kept opening new ones. Each is read to its end
before the next is asked for, since rclone has the connection back only then: over FTP the next part
logged in anew otherwise. That, and a size worked out with the login counted in, cost 0.6 s of the 1.9 s
that 512 MiB took.

Loopback's packets of 64 KiB make such a comparison unreliable: with no packet lost, TCP at times fell
back to one packet for each round trip, under librse and rclone alike, and one copy of 2 GiB took 7.0 s
where the others took 4.0 to 4.8 s.
