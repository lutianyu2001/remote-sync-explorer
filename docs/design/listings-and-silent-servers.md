# Listings and Silent Servers

<p align="right">
    <strong>English</strong> | <a href="./../zh_CN/design/listings-and-silent-servers.md">中文</a>
</p>

How a pane lists a directory, what it shows while a server is slow or silent, and when
it shows an earlier listing instead of waiting. How to use rse is in the
[README](../../README.md).

## The Parts

| Part | File | Does |
| --- | --- | --- |
| Pane state | `src/app.rs` (`Pane`, `Shown`, `Refresh`) | what a pane shows, and how up to date it is |
| Kept listings | `src/listings.rs` | the last 200 directories listed this session |
| Browse workers | `src/exec.rs` (`browse_worker`, `list_entries`) | run listings as rclone jobs, stop those nobody waits for |
| Listing jobs | `librse/src/rclone/api.rs` (`list_job`, `listed`) | start `operations/list` as a job with its own timeouts |
| Keepalive watch | `src/rclone/heartbeat.rs` | read ssh's log, tell unanswered keepalives |
| ssh masters | `src/rclone/system_ssh.rs` (`open`, `keepalive_of`, `watch`) | start masters with keepalives, start and stop their watch |
| Footer | `src/ui/panes.rs` (`refresh_note`, `with_wait`, `draw_list`) | the line under the list, and the rows while loading |

## A Listing, from Request to Rows

1. Going to a directory clears what belonged to the old one: marks, filter, cursor and
   view. If rse listed the directory earlier this session, those entries show at once,
   with the time they were listed; otherwise the pane shows `..` (when there is a
   parent) and the loading note under it.
2. The pane asks for a listing. Each request has a number, and only the pane's latest
   one counts.
3. One of two browse workers runs the listing as an rclone job and checks it often,
   from every 1 ms up to every 50 ms. Before each check it asks whether the pane still
   wants this request; if not, it stops the job. A request the pane gave up before it
   started never starts a job.
4. The result goes to the pane only if it is still the pane's latest request. An
   outdated result is dropped, and the pane's own directory is listed if it still loads.

So a pane has at most one listing under way, and a listing that hangs holds a worker
only until the pane moves on.

A listing gives up on connecting after 15 s (`LIST_CONNECT_TIMEOUT`) and on a silent
connection after 60 s (`LIST_IDLE_TIMEOUT`); transfers keep rclone's 60 s and 5 minutes.
The 60 s count only while nothing arrives, so a listing that keeps receiving data runs
as long as it needs. rclone may repeat a timed-out call up to 10 times; it logs those
retries only at debug level, so the pane cannot show them.

## What a Pane Shows

| State | Entries are | Footer |
| --- | --- | --- |
| Latest | the latest listing, or none yet | as the refresh stands |
| Earlier | an earlier listing, being refreshed | `list from <time>, refreshing…` |
| Held | an earlier listing whose refresh waits until the user is done | `list from <time>` |
| Failed | an earlier listing whose refresh failed | `list from <time>, no connection` or `…, refresh failed` |

`<time>` is `HH:MM:SS` for a listing made today, `MM-DD HH:MM` otherwise. When the
refresh of an earlier listing succeeds, the new entries take the old ones' place, the
cursor stays on its entry, and the footer tells what changed
(`refreshed at <time> · 2 new, 1 gone`, or `no change`).

While a directory loads:

- the list keeps `..`, so Backspace, or Enter on it, goes back up at once; under it the
  pane says `loading…`;
- after 5 s (`WAIT_TOLD`) the note adds how long it has waited (`waiting 7 s`); so do
  `refreshing…` and the footer of an earlier listing being refreshed.

### A Failed Refresh

An earlier listing stays when its refresh fails, and the error goes to the error log
(`E`). The footer says `no connection` for a remote, `refresh failed` otherwise. Two
cases show the error panel instead:

- an error about the directory itself (not found, not a directory, permission denied),
  which also drops the directory from the kept listings;
- a refresh the user asked for (Ctrl+R): the panel then offers the host field of a
  server that cannot be reached.

## Kept Listings

rse keeps the entries and time of the last 200 directories listed (`KEPT`), in memory,
for the session only. A directory listed again moves to the newest place; the oldest
goes first. A directory leaves them when:

- rse itself changed it (copy, move, rename, delete, mkdir) and no pane shows it; the
  panes that do show it are listed again, which keeps it anew;
- listing it failed with an error about the directory itself.

A kept listing may be out of date through others' changes, so it shows its time and is
refreshed whenever shown.

## Refreshes Held While the User Works

A refresh replaces the rows, and would move what the user is about to act on. So while
the user works on a pane's entries, the refresh of an earlier listing there waits.

The user works on the entries while any of these holds:

- entries are marked;
- a drag is under way; releasing it opens the drop menu by default
  (`drop_action = "ask"`), which counts until it closes;
- a dialog that acts on entries is open: a confirmation, a conflict, the drop menu, or
  an input for mkdir, rename or go to.

Moving the cursor, scrolling and filtering do not count.

rse looks again after every key, click and tick. When the pane shows a listing, the
user works on it and did not ask for the refresh, a listing under way is given up (its
rclone job is stopped) and the pane shows the earlier listing as held. Once the user is
done (nothing marked, no drag, no such dialog; queueing a job closes its confirmation),
the pane is listed again.

Two kinds of refresh never wait:

- one the user asked for;
- one an operation makes on finding entries gone: a rename whose entry has gone or
  whose new name exists, a copy or move whose sources are missing. The dialog that
  follows asks the user to look at the pane, which must then show the directory as it
  is.

## Keepalives of an ssh Server

sftp goes through an OpenSSH master connection (README, SFTP Through OpenSSH). When the
server stops answering, a listing hangs until ssh or rclone gives up; meanwhile the pane
tells what ssh is doing.

### Turning Them On

rse starts each master it closes itself with `-vvv` and keepalives:

- the user's `ServerAliveInterval` and `ServerAliveCountMax`, when `ssh -G` shows an
  interval for the host;
- otherwise `ServerAliveInterval=15` and `ServerAliveCountMax=3` (`KEEPALIVE`): ssh
  gives up 45 s after the server's last word.

A master the user's `ControlPersist` keeps after rse quits gets neither, since nobody
would read its growing log after rse, and is not watched.

### Reading the Log

ssh appends to its log (`-E`). At `-vvv` it writes (OpenSSH 9.6p1):

- `debug3: send packet: type 80` for each keepalive;
- `debug3: receive packet: type <n>` for anything from the server;
- `Timeout, server <host> not responding.` when it gives up.

A thread per master reads the new lines every 250 ms and counts the keepalives sent
since the server last sent anything. Once the first of them has gone unanswered for 2 s
(or half the interval, if less), the pane is told how many are unanswered, of how many,
and when the latest one's wait ends. Each later keepalive is told at once, and the
silence is over once the server answers or ssh gives up. Past 1 MiB the log is emptied,
and ssh goes on appending; a line ssh writes between a read and the emptying is lost.

An answer can be among the lost lines, so the log alone could keep a pane waiting for
good. ssh sends the next keepalive as soon as one's wait ends, unless the server has
sent something meanwhile. So when the wait is over by 2 s with no keepalive after it, the
server has answered: the silence is over, and the count starts again from the next
keepalive, as ssh's does.

The log also holds what the login shows the user. rse leaves out the debug lines and
ssh's account of the connection (`OpenSSH_…`, `Authenticated to …`, the bytes sent and
received), so the login's messages and the errors rse reads are those of a log without
`-vvv`.

### Telling the User

A master can serve several remotes (`box`, `:sftp,host=box`), and its news goes to
every pane on that server, whichever name it was opened by.

While a keepalive is unanswered, the footer of each such pane says, in yellow and before
anything else, `no answer, retry 2/3, 9 s left`: the count, and the seconds until ssh
sends the next keepalive or gives up, counted down each tick. When ssh gives up, the
master ends and the listing fails: an earlier listing then says `no connection`, and a
directory never listed shows the error panel.

The count is of keepalives sent, not of time: after the computer sleeps, ssh sends the
next keepalive on waking and the count goes on from there. A login waiting for a
password or code is not counted, since keepalives start once the master is up.

A watch ends when its master is replaced, when rse closes its masters (which also
removes the logs), when its log is gone, or when ssh gives up.
