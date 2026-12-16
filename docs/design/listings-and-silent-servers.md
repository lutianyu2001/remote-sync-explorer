# Listings and Silent Servers

Last updated: 2026-12-16

The design of how a pane lists a directory, what it shows while a server is slow or
silent, and when it shows an earlier listing instead of waiting: what each part does,
where it lives, and the rules between them. For working on rse; how to use it is in the
[README](../../README.md).

## The Parts

| Part | File | Does |
| --- | --- | --- |
| Pane state | `src/app.rs` (`Pane`, `Shown`, `Refresh`) | what a pane shows, and how up to date it is |
| Kept listings | `src/listings.rs` | the last 200 directories listed this session |
| Browse workers | `src/exec.rs` (`browse_worker`, `list_entries`) | run listings as rclone jobs, stop those nobody waits for |
| Listing jobs | `src/rclone/api.rs` (`list_job`, `listed`) | start `operations/list` as a job with its own timeouts |
| Keepalive watch | `src/rclone/heartbeat.rs` | read ssh's log, tell unanswered keepalives |
| ssh masters | `src/rclone/system_ssh.rs` (`open`, `keepalive_of`, `watch`) | start masters with keepalives, start and stop their watch |
| Footer | `src/ui/panes.rs` (`refresh_note`, `with_wait`, `draw_list`) | the line under the list, and the rows while loading |

## A Listing, from Request to Rows

1. `App::go` sets the pane's location and clears what belonged to the old one (marks,
   filter, cursor, view). When `Listings` has the directory, its entries show at once
   (`Shown::Earlier`, `listed_at` their time); otherwise the pane shows `..` (when there
   is a parent) with the loading note under it.
2. `request_listing` gives the pane a new generation, sends a `List` request to the
   browse workers, and starts the wait clock (`loading_since`).
3. A browse worker (there are two) runs `list_entries`: it starts the listing as an
   rclone job (`_async`) and polls `job/status`, from every 1 ms up to every 50 ms.
   Before each poll it checks that the generation is still wanted (`exec.set_wanted`);
   if not, it calls `job/stop` and returns `ListSkipped`. A request unwanted before it
   starts never starts a job.
4. `App::on_listed` takes the result if the generation is still the pane's. An outdated
   result is dropped, and the pane's own directory is listed if the pane still loads.

Each pane has at most one listing in flight. A listing that hangs holds a worker only
until the pane moves on: the next poll then stops it.

A listing job carries `_config` with `ConnectTimeout = 15s` and `Timeout = 60s`
(`LIST_CONNECT_TIMEOUT`, `LIST_IDLE_TIMEOUT`), for that job alone; transfers keep
rclone's 60 s and 5 minutes. `Timeout` is an idle timeout, so a listing that keeps
receiving data runs as long as it needs. rclone's low-level retries (10 by default) may
repeat a timed-out call; it logs them only at debug level, so the pane cannot show them.

## What a Pane Shows

| `Shown` | Entries are | Footer |
| --- | --- | --- |
| `Latest` | the latest listing, or none yet | as `Refresh` says |
| `Earlier` | an earlier listing, being refreshed | `list from <time>, refreshing…` |
| `Held` | an earlier listing whose refresh waits until the user is done | `list from <time>` |
| `Failed { unreachable }` | an earlier listing whose refresh failed | `list from <time>, no connection` or `…, refresh failed` |

`<time>` is `HH:MM:SS` for a listing made today, `MM-DD HH:MM` otherwise. When the
refresh of an earlier listing succeeds, `Shown` becomes `Latest`, the new entries take
the old ones' place with the cursor kept on its entry, and the footer tells what changed
(`refreshed at <time> · 2 new, 1 gone`, or `no change`).

While a directory loads:

- the list keeps `..`, so Backspace, or Enter on it, goes back up at once; under it the
  pane says `loading…`;
- after 5 s (`WAIT_TOLD`) the note adds how long it has waited (`waiting 7 s`), counted
  in `on_tick`; so do `refreshing…` and the footer of an earlier listing being refreshed.

### A Failed Refresh

An earlier listing stays when its refresh fails, and the error goes to the error log
(`E`). The footer says `no connection` for a remote, `refresh failed` otherwise. Two
exceptions show the error panel instead:

- an error about the directory itself (`is_about_directory`: not found, not a
  directory, permission denied), which also drops the directory from `Listings`;
- a refresh the user asked for (Ctrl+R, `Refresh::Running`): the panel then offers the
  host field of a server that cannot be reached.

## Kept Listings

`Listings` keeps the entries and time of the last 200 directories listed (`KEPT`), in
memory, for the session only. A directory listed again moves to the newest place; the
oldest goes first. A directory leaves it when:

- rse itself changed it (copy, move, rename, delete, mkdir) and no pane shows it:
  `reload_showing` drops it, and reloads the panes that do show it, which keep it anew;
- listing it failed with an error about the directory itself.

A kept listing may be out of date through others' changes. It shows its time and is
refreshed whenever shown; an operation on an entry gone since fails as on any listing.

## Refreshes Held While the User Works

A refresh replaces the rows, and would move what the user is about to act on. So while
the user works on a pane's entries, the refresh of an earlier listing there waits.

The user works on the entries (`operating_on`) while any of these holds:

- entries are marked;
- a drag is under way (`Drag::Dragging`); releasing it opens the drop menu by default
  (`drop_action = "ask"`), which counts until it closes;
- a dialog that acts on entries is open (`Dialog::acts_on_entries`): a confirmation, a
  conflict, the drop menu, or an input for mkdir, rename or go to.

Moving the cursor, scrolling and filtering do not count.

`hold_refreshes` runs after every event. Where `holds_refresh` is true (the pane shows a
listing, the user works on it, and did not ask for the refresh), a listing under way is
given up: the generation moves on, so the worker stops the rclone job, and `Shown`
becomes `Held`. Once the user is done (nothing marked, no drag, no such dialog; queueing
a job closes its confirmation), the pane is listed again.

Two kinds of refresh never wait:

- one the user asked for (`Refresh::Running`);
- one an operation makes on finding entries gone (`relist_found_changed`: a rename
  whose entry has gone or whose new name exists, a copy or move whose sources are
  missing). The dialog that follows asks the user to look at the pane, which must then
  show the directory as it is.

## Keepalives of an ssh Server

sftp goes through an OpenSSH master connection (README, SFTP Through OpenSSH). When the
server stops answering, a listing hangs until ssh or rclone gives up; meanwhile the pane
tells what ssh is doing.

### Turning Them On

`SystemSsh::open` starts each master rse closes itself with `-vvv` and keepalives:

- the user's `ServerAliveInterval` and `ServerAliveCountMax`, when `ssh -G` shows an
  interval for the host;
- otherwise `ServerAliveInterval=15` and `ServerAliveCountMax=3` (`KEEPALIVE`): ssh
  gives up 45 s after the server's last word.

A master the user's `ControlPersist` keeps after rse quits gets neither, since nobody
would read its growing log after rse, and is not watched. Nothing is turned on until
`set_heartbeat` is called (`main.rs`, `ask_in_interface`).

### Reading the Log

ssh appends to its log (`-E`). At `-vvv` it writes (OpenSSH 9.6p1):

- `debug3: send packet: type 80` for each keepalive;
- `debug3: receive packet: type <n>` for anything from the server;
- `Timeout, server <host> not responding.` when it gives up.

A `Watcher` thread per master reads the new lines every 250 ms, and its `Tracker` counts
the keepalives sent since the server last sent anything. Once the first of them is
unanswered for 2 s (or half the interval, if less), the sink is told a `Beat`: how many
are unanswered, of how many, and when the latest one's wait ends. Each later keepalive
is told at once, and `None` once the server answers or ssh gives up. Past 1 MiB the log
is emptied, and ssh goes on appending.

The log also holds what the login shows the user. `told_lines` drops the debug lines and
ssh's account of the connection (`OpenSSH_…`, `Authenticated to …`, the bytes sent and
received), so the login's messages (`ssh_said`) and the error `classify` reads are
those of a log without `-vvv`.

### Telling the User

The sink sends `Event::Heartbeat { names, beat }` with the fs names using the master
(`box`, `:sftp,host=box`); `watch_also` adds a name when another remote starts using a
master already up. `App` keeps the latest beat by fs name, and `App::beat` finds a
pane's by the part of its location before the remote colon, so both panes on one server
show it.

While a keepalive is unanswered, the footer of each pane on that server says, in yellow
and before anything else, `no answer, retry 2/3, 9 s left`: the count, and the seconds
until ssh sends the next keepalive or gives up, counted down each tick. When ssh gives
up, the master ends and the listing fails: an earlier listing then says `no
connection`, and a directory never listed shows the error panel.

The count is of keepalives sent, not of time: after the computer sleeps, ssh sends the
next keepalive on waking and the count goes on from there. A login waiting for a
password or code is not counted, since keepalives start once the master is up.

A watch ends when its master is replaced, when `close_masters` runs (which also removes
the logs), when its log is gone, or when ssh gives up.

## Tests

| What | Where |
| --- | --- |
| `..` while loading; an earlier listing on going back, refreshed, with its footer | `src/app_tests.rs`: `the_parent_row_is_there_while_a_directory_lists` |
| refreshes held by marks and dialogs, not by the cursor | `marking_gives_up_the_refresh_until_nothing_is_marked`, `a_dialog_holds_the_refresh_until_it_closes`, `moving_the_cursor_keeps_the_refresh` |
| the wait told after 5 s | `a_long_listing_says_how_long_it_has_waited` |
| a failed refresh keeps the earlier listing; Ctrl+R shows the error | `a_failed_refresh_keeps_the_earlier_listing_until_the_user_refreshes` |
| the keepalive footer | `a_silent_server_is_told_with_its_keepalives` |
| kept listings, oldest dropped first | `src/listings.rs` |
| a listing nobody waits for is stopped | `src/exec.rs`: `a_running_listing_nobody_waits_for_is_stopped` |
| real rclone: listing jobs, a server that never answers | `tests/listing_jobs.rs` |
| keepalive counting, the watcher, filtered log lines | `src/rclone/heartbeat.rs` |
| a real sshd behind a proxy that goes silent | `tests/sftp_ssh.rs`: `the_keepalives_of_a_silent_server_are_told_until_ssh_gives_up` |
