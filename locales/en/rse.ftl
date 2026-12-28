# English interface text. Every message here must also be in `zh-CN/rse.ftl`;
# `cargo test` checks that both files define the same messages and that all are used.

## Common

items = { $count ->
    [one] 1 item
   *[other] { $count } items
}
list-separator = {", "}
cause-separator = {": "}
too-small = terminal too small

## Windows

window-address = Address
window-host = Host
window-local = Local
window-remote = Remote
window-transfers = Transfers
window-terminal = Terminal
tag-local = Local
marked = [{ $count } marked]

## Key hints at the bottom

hint-rename = Rename
hint-settings = Settings
hint-copy = Copy
hint-move = Move
hint-mkdir = Mkdir
hint-delete = Delete
hint-remote = Remote
hint-filter = Filter
hint-help = Help
hint-quit = Quit

## Overwrite mode: the row across the top while it is on, and the status when it is turned on or off

overwrite-mode = Overwrite mode
overwrite-mode-note = existing files are overwritten without asking; { $key } turns it off
overwrite-on = overwrite mode on: existing files are overwritten without asking
overwrite-off = overwrite mode off: existing files are asked about again

## Address bar

address-revising = [Revising]
address-hint = path, remote:path or ftp://me@box/pub
address-path-hint = path on this server; empty for its root
empty-path = empty path
unknown-protocol = unknown protocol `{ $name }://` (known: `sftp`, `ftp`, `ftps`, `smb`, `webdav`, `webdavs`)
needs-host = `{ $scheme }://` needs a host, e.g. `{ $scheme }://me@box`
ipv6-bracket = missing ] after the IPv6 address
bad-port = bad port: `{ $port }`
host-only = only a host goes here, e.g. `me@box:2222`

## Panes

pane-error = error: { $error }
pane-loading = { $spinner } loading…
pane-empty = (empty)
pane-no-match = (nothing matches)
refreshing = { $spinner } refreshing…
refreshed = refreshed at { $time }
refresh-same = no change
refresh-added = { $count } new
refresh-removed = { $count } gone
refresh-changed = { $count } changed
earlier-listing = list from { $time }
earlier-listing-refreshing = { $spinner } list from { $time }, refreshing…
earlier-listing-unreachable = list from { $time }, no connection
earlier-listing-failed = list from { $time }, refresh failed
waited = waiting { $seconds } s
server-silent = no answer, retry { $tried }/{ $of }, { $seconds } s left
dir-size = <DIR>
sort-name = name
sort-size = size
sort-time = time
sorted-by = sorted by { $key }
column-name = Name
column-size = Size
column-time = Modified

## Terminal (under the panes, a shell on the server a pane shows)

terminal-connecting = { $spinner } connecting…
terminal-starting = { $spinner } starting the shell…
terminal-not-ssh = A terminal opens only on the local disk or on a server reached through ssh
terminal-disabled = The terminal is turned off (-T)
terminal-failed = terminal: { $error }
terminal-cd-control = terminal: the directory's name holds a control character, so it is not typed into the shell
terminal-sync-on = terminal: it and the pane now keep to the same directory
terminal-sync-off = terminal: it and the pane now go their own ways
terminal-cd-unknown = terminal: cannot tell whether a command runs in the shell, so it stays where it is

## Operations

op-copy = copy
op-move = move
op-delete = delete
op-copy-title = Copy
op-move-title = Move
op-delete-title = Delete
nothing-selected = nothing selected
rename-nothing = Move the cursor to the entry to rename
same-directory = source and target are the same directory
into-itself = cannot put a directory inside itself
checking-source = checking the source…
checking-target = checking the target…
all-skipped = nothing to do: all items skipped
queued = { $op } { $count ->
    [one] 1 item
   *[other] { $count } items
} queued
batch-done = { $op } { $count ->
    [one] 1 item
   *[other] { $count } items
} done
batch-failed = { $op }: { $failed } of { $count } failed; { $key } shows why
probe-late = { $op } not started: a check finished while another dialog was open
probe-failed = cannot check the target: { $error }
probe-source-failed = cannot check the source: { $error }
drop-dialog = nothing dropped: a dialog opened during the drag
mkdir-failed = cannot create `{ $name }`: { $error }
rename-failed = cannot rename to `{ $name }`: { $error }
rename-missing = cannot rename `{ $name }`: `{ $dir }` no longer has it
cleanup-failed = moved, but cannot remove the source directory in `{ $dir }`: { $error }
name-invalid = invalid name
name-slash = a name cannot contain `/`
name-exists = `{ $name }` already exists
password-failed = cannot use the password: { $error }
listing-failed = listing `{ $dir }`: { $error }
names-unsafe = `{ $dir }`: left out { $count ->
    [one] an entry whose name
   *[other] { $count } entries whose names
} could lead out of it, such as ..
listing-remotes-failed = listing remotes: { $error }
ssh-hint = hint: sftp remotes using the `ssh` option need non-interactive login: a key, ssh-agent or an existing `ControlMaster` connection

## Transfer queue

queue-idle = idle
queue-running = { $count } running
queue-queued = { $count } queued
queue-done = { $count } done
queue-failed = { $count } failed
queue-retrying = { $count } retrying
queue-elsewhere = { $count } paused between other places
queue-keys = x cancel · r { $r } · R chunked · c clear · Esc back
queue-key-retry = retry
queue-key-redo = redo
job-to = { $op } { $name } → { $dir }
job-in = { $op } { $name } in { $dir }
job-queued = queued
job-checking = { $spinner } checking
job-done = done
job-failed = failed: { $error }
job-retrying-in = retry { $attempt }/{ $of } in { $seconds } s: { $error }
job-retrying = { $job }: failed, retry { $attempt } of { $of } in { $seconds } s: { $error }
job-not-chunkable = { $job }: its target cannot take files in chunks; { $key } retries it as it is
job-cancelled = cancelled
job-skipped = skipped
job-redone = (redone)
# A job's details, shown with a double click.
job-queued-at = Queued at { $time }
job-done-at = Done at { $time }
job-ended-at = Ended at { $time }
job-redos = Redone { $count ->
    [one] once
   *[other] { $count } times
}
redo-done = succeeded
redo-failed = failed
redo-running = running
redos-more = (more)
redos-fewer = (less)
job-exists = `{ $name }` already exists there
job-source-missing = `{ $dir }` no longer has `{ $name }`
job-stopping = stopping…
job-starting = { $spinner } starting
job-listing = { $spinner } listing, { $count } entries so far
job-lost = lost track of rclone job { $id }: { $error }
job-failed-unknown = job failed

## Dialogs

button-ok = OK
button-cancel = Cancel
button-back = Back
button-overwrite = Overwrite
button-skip = Skip
button-overwrite-all = Overwrite all
button-skip-all = Skip all
keep-permissions = Keep permissions
keep-permissions-key = (Space)
button-stop-and-quit = Pause and quit
button-pause-and-leave = Pause and leave
button-stay = Stay
button-drop-copy = Copy
button-drop-move = Move
# The drop menu's choices that keep permissions: a name a line, from the longest to the
# shortest; a menu too narrow for one takes the next.
button-drop-copy-permissions =
    Copy (with permissions)
    Copy (w/ permissions)
    Copy (permissions)
    Copy (w/ perms)
    Copy (perms)
button-drop-move-permissions =
    Move (with permissions)
    Move (w/ permissions)
    Move (permissions)
    Move (w/ perms)
    Move (perms)
button-retry-now = Retry now
button-retry-chunked = Retry in chunks
button-later = Later
button-skip-missing = Skip them
button-keep-failed = Keep failed
confirm-title = { $op }?
confirm-from = from  { $dir }
confirm-to = to    { $dir }
confirm-in = in    { $dir }
summary = { $items } ({ $details })
summary-files = { $size } in { $count ->
    [one] 1 file
   *[other] { $count } files
}
summary-dirs = { $count ->
    [one] 1 directory
   *[other] { $count } directories
}
and-more = … and { $count } more
note-merge = Directories are merged into existing ones: identical files are skipped, different files are overwritten.
note-cross-remote-move = Across remotes a move copies, then deletes the source. If cancelled midway, files already copied are already gone from the source.
note-delete-dirs = Directories are deleted including all subdirectories.
note-no-undo = This cannot be undone.
conflict-title = Already exists
conflict-exists = `{ $name }` already exists in `{ $dir }`
conflict-existing = existing  { $entry }
conflict-new = new       { $entry }
conflict-progress = conflict { $index } of { $count }
note-dirs-merged = The directories are merged: identical files are skipped, different files are overwritten.
conflict-job = { $job } did not start:
conflict-job-note = { $count ->
    [1] Cancel leaves the job failed in the queue; retrying it checks the target again.
   *[other] Cancel leaves the { $count } jobs not yet decided failed in the queue; retrying one checks its target again.
}
missing-title = No longer there
missing-intro = `{ $dir }` no longer has:
missing-reloaded = The pane now shows the directory as it is.
missing-skip-note = Skip them: { $op } the other { $count ->
    [one] item
   *[other] { $count } items
}.
missing-cancel-note = Cancel: nothing is queued.
missing-job-note = { $count ->
    [1] Skip: leave the job undone. Keep failed: it stays failed in the queue; retrying it checks its source again.
   *[other] Skip: leave this job undone. Keep failed: the { $count } jobs not yet decided stay failed in the queue; retrying one checks its source again.
}
missing-progress = job { $index } of { $count }
failed-title = Transfer failed
failed-intro = { $count ->
    [1] A job failed
   *[other] { $count } jobs failed
}{ $retries ->
    [0] {""} (automatic retries are off):
   *[other] {""} after { $retries } automatic retries each:
}
failed-more = …and { $count } more
failed-retry-note = Retry now: try again at once; a file that can resume goes on where it stopped.
failed-chunked-note = Retry in chunks: files larger than { $size } go in chunks, each sent again by itself when it fails, and the target puts them together once all have arrived ({ $count } of { $total } can; the others are retried as they are).
failed-later-note = Later: the jobs stay failed in the transfer window ({ $queue }); select one there and press { $retry } to retry it, { $chunked } to retry it in chunks.
note-overwrite-mode = Overwrite mode is on: what the target has of these names is overwritten without asking.
entry-dir = directory
entry-modified = { $size }, modified { $time }
quit-title = Quit
quit-note = Quitting pauses the transfers; they go on at the next start. These cannot go on from where they stop, so the file under way starts over:
leave-title = Leave
leave-note = Leaving pauses the transfers between these two places; they go on when you come back. These cannot go on from where they stop, so the file under way starts over:
interrupted-file = `{ $file }`: { $done } of { $size } would be sent again
interrupted-done = { $job }: done, nothing is lost
interrupted-running = { $job }: running
queue-not-saved = The unfinished transfers could not be saved in `{ $path }`: { $error }
queue-not-loaded = The transfers left unfinished last time could not be read from `{ $path }`: { $error }
queue-held = Another rse is running: the transfers left unfinished in `{ $path }` stay with it, and this one saves none
mkdir-title = New directory
mkdir-prompt = Name of the new directory in `{ $dir }`:
rename-title = Rename
rename-prompt = New name for `{ $name }`:
login-title = Log in
login-prompt = Password for `{ $address }` (empty for none):
ssh-title = SSH login
ssh-remember = Remember password
ssh-remember-key = (Tab)
ssh-notice-title = Why you are asked
text-copied = Copied
login-script-running = Logging in to `{ $host }` with its login script…
login-script-failed = The login script for `{ $host }` gave no answer: { $error }
login-script-refused = `{ $host }` did not accept the login script's answer.
login-script-timed-out = not done within { $seconds } seconds
remotes-title = Remotes  (type to filter)
remotes-filter = filter: { $filter }
remotes-none = no match
remote-local = Local (~)
remotes-how = No remotes in `rclone.conf` yet: add one with `rclone config`. A server opens without one too: press { $key } and type its address, such as sftp://me@box.
errors-title = Error log, newest first  (Esc to close)
errors-none = No errors.

## The settings page

settings-title = Settings
settings-keys = Enter change · ←→ switch · Del default · Esc close
settings-keys-typing = Enter save · Esc leave as it was
settings-keys-choosing = ↑↓ choose · Enter take it · Esc leave as it was
settings-saved = Saved `{ $key }`
settings-saved-restart = Saved `{ $key }`: it holds from the next start of rse
settings-failed = Not saved: { $error }
settings-unreadable = Cannot read the settings: { $error }
settings-no-file = there is no settings file to write (no home directory)
settings-by-hand = `{ $path }` is written in a way `{ $key }` cannot be put into; change it there by hand
settings-not-a-number = `{ $text }` is not a number
settings-default = default: { $value }
settings-restart = holds from the next start
settings-above-variable = for this run { $value }, from the environment variable `{ $variable }`
settings-above-command-line = for this run { $value }, from `--set` on the command line
settings-on = On
settings-off = Off
settings-section-rclone = rclone
settings-section-ui = Interface
settings-section-jobs = Jobs
settings-section-login_scripts = Login scripts
settings-section-keys = Keys
setting-login_scripts-name = Login script
setting-login_scripts = The command that answers this server's questions when logging in
choice-ui-hidden_scope-server = This server
choice-ui-hidden_scope-both = Both panes
choice-ui-multi_select_modifier-ctrl = Ctrl
choice-ui-multi_select_modifier-alt = Alt
choice-ui-drop_action-ask = Ask
choice-ui-drop_action-copy = Copy
choice-ui-language-auto = System
choice-ui-language-en = English
choice-ui-language-zh-CN = 简体中文
choice-ui-key_mode-default = Default
choice-ui-key_mode-vi = vi (vifm)
choice-jobs-engine-auto = Automatic
choice-jobs-engine-rclone = rclone only
setting-rclone-config-name = rclone config file
setting-rclone-transfers-name = Parallel transfers
setting-rclone-checkers-name = Parallel checkers
setting-rclone-browse_threads-name = Browsing threads
setting-rclone-system_ssh-name = Use the system's ssh
setting-ui-left-name = Left pane starts at
setting-ui-right-name = Right pane starts at
setting-ui-show_hidden-name = Show hidden files
setting-ui-hidden_scope-name = Hidden files key
setting-ui-mouse-name = Mouse
setting-ui-multi_select_modifier-name = Multi-select modifier
setting-ui-drop_action-name = Drop action
setting-ui-language-name = Language
setting-ui-key_mode-name = Keys
setting-jobs-max_concurrent-name = Concurrent jobs
setting-jobs-poll_ms-name = Progress interval (ms)
setting-jobs-engine-name = Transfer engine
setting-jobs-checksum-name = Compare by checksum
setting-jobs-keep_permissions-name = Keep permissions
setting-jobs-retries-name = Automatic retries
setting-jobs-retry_delay-name = First retry after (s)
setting-jobs-retry_backoff-name = Exponential backoff
setting-jobs-chunked_retry-name = Retry in chunks
setting-jobs-chunk_size-name = Chunk size (MiB)
setting-rclone-config = The `rclone.conf` to use; empty for rclone's own default
setting-rclone-transfers = Files one job transfers at the same time (`rclone --transfers`)
setting-rclone-checkers = Files one job compares at the same time (`rclone --checkers`)
setting-rclone-browse_threads = Threads for listings and other short calls
setting-rclone-system_ssh = Reach sftp servers through the system's ssh, with one login per server
setting-ui-left = Where the left pane starts
setting-ui-right = Where the right pane starts; empty for the root of the first remote
setting-ui-show_hidden = Show dot files
setting-ui-hidden_scope = What the key for dot files acts on: server (the active pane's), or both panes
setting-ui-mouse = Use the mouse
setting-ui-multi_select_modifier = The key held while clicking to mark several entries
setting-ui-drop_action = What dropping dragged entries does: ask (copy, move or cancel), or copy at once
setting-ui-language = The interface language; auto follows the system's
setting-ui-key_mode = The keys: `default` (mc's function keys and single letters, which `[keys]` changes), or `vi`, vifm's keys (`dd`, `cw`, `gg`, `:cd`, `/` search); `[keys]` holds only in the default mode
setting-jobs-max_concurrent = Jobs running at the same time; the others wait
setting-jobs-poll_ms = Milliseconds between two readings of the transfers' progress
setting-jobs-engine = What copies and moves: auto uses rsync where it can and rclone elsewhere, rclone never rsync
setting-jobs-checksum = Tell files apart by checksum, not by size and modification time
setting-jobs-keep_permissions = Copies and moves keep the source's permissions unless you untick it in their dialog
setting-jobs-retries = How many more times a failed job is tried by itself before you are asked; 0 asks at once
setting-jobs-retry_delay = Seconds before the first retry of a failed job
setting-jobs-retry_backoff = Each further retry waits twice as long as the one before, up to 5 minutes; off, every retry waits the same
setting-jobs-chunked_retry = Retries send files larger than a chunk in chunks, each chunk sent again by itself when it fails, where the target puts a file together from them (S3 and other multipart uploads); other targets are retried as they are
setting-jobs-chunk_size = Retries in chunks send files larger than this many MiB in chunks of it; object storage (S3 and the like) cuts them at the `chunk_size` of its remote in `rclone.conf` instead

## Help

help-title = Help  (Esc to close)
help-start = Getting started
help-start-panes = Each pane shows a directory: on the local disk, a server or an rclone remote. { $switch } switches between them.
help-start-open = To open a server, press { $goto } and type its address (sftp://me@box/srv, ftp://…, smb://…); { $remote } picks a remote from `rclone.conf`, or the local disk.
help-start-copy = Mark entries with { $mark }; { $copy } copies them to the other pane's directory, { $move } moves them. The Transfers window shows the progress.
help-start-more = The whole manual: `man rse`, and the README.
help-keys = Keys
help-mouse = Mouse
help-shift = Hold Shift while dragging to select text in most terminals.
help-function-keys = Without function keys: Alt with a digit, or Esc and then the digit (not in vi mode, where that digit is a count), is that F key (0 is F10, q F11, w F12).
mouse-click = click
mouse-click-does = move the cursor, clear marks
mouse-blank = click blank space
mouse-blank-does = clear marks
mouse-mark = { $modifier }+click, right click
mouse-mark-does = mark or unmark
mouse-range = { $modifier }+click, Shift+click
mouse-range-does = mark from the cursor to there
mouse-double = double click
mouse-double-does = open directory (`..` goes up) / copy file to the other pane
mouse-wheel = wheel
mouse-wheel-does = scroll the pane under the pointer
mouse-scrollbar = drag the scrollbar
mouse-scrollbar-does = scroll the pane (a click on the track jumps there)
mouse-arrows = click its ▴ / ▾
mouse-arrows-does = scroll the pane up / down one row
mouse-address = click the address bar
mouse-address-does = edit the address
mouse-star = click ☆ / ★
mouse-star-does = bookmark the address / remove the bookmark
mouse-star-menu = right click or hold it
mouse-star-menu-does = open the bookmarks
mouse-button = click the ↻ / > button
mouse-button-does = reload / go to the edited address
mouse-sync = click the ⇅ button
mouse-sync-does = keep the pane and its terminal in the same directory, or stop (lit while they are)
mouse-drag = drag
mouse-drag-does = copy or move (marked entries if you drag a marked one)
mouse-cancel = click ✕ in the queue
mouse-cancel-does = cancel that job

## Command line (`rse --help` and its errors)

cli-about = Dual-pane terminal file manager for local paths and rclone remotes
cli-usage-heading = Usage:
cli-usage = rse [OPTIONS] [LEFT] [RIGHT]
cli-arguments = Arguments:
cli-options = Options:
cli-left = Initial location of the left pane, e.g. `~/work`
cli-left-value = LEFT
cli-right = Initial location of the right pane, e.g. `nas:backup`. Given alone, a remote opens here instead of on the left
cli-right-value = RIGHT
cli-config = remote-sync-explorer config file
cli-bookmarks = Bookmarks file to use instead of `bookmarks.toml` in the config directory
cli-set = Set a setting for this run, e.g. `ui.show_hidden=true` (may be given more than once)
cli-set-value = KEY=VALUE
cli-rclone-config = rclone config file
cli-path-value = PATH
cli-ask-password = Ask for the rclone config password before starting
cli-forget-password = Forget the ssh password remembered for LOGIN (`user@host`) and exit
cli-login-value = LOGIN
cli-rcd = Use an `rclone rcd` that is already running
cli-url-value = URL
cli-rc-user = User for `--rcd`
cli-user-value = USER
cli-rc-pass = Password for `--rcd` (better: the `RCLONE_RC_PASS` environment variable)
cli-pass-value = PASS
cli-no-terminal = Turn the terminal off: no shell can be opened, locally or on a server
cli-version = Print the remote-sync-explorer and rclone versions
cli-licenses = Print the licenses of remote-sync-explorer and of the third-party code built into it
cli-man = Print the manual (man rse), in the interface language
cli-help = Print help
cli-error = error:
cli-tip = tip:
cli-unexpected-argument = unexpected argument { $arg } found
cli-after-dashes = to pass { $arg } as a value, use { $escaped }
cli-similar = { $count ->
    [one] a similar argument exists: { $args }
   *[other] some similar arguments exist: { $args }
}
cli-needs-value = a value is required for { $arg } but none was supplied
cli-invalid-value = invalid value { $value } for { $arg }
cli-unexpected-value = unexpected value { $value } for { $arg } found; no more were expected
cli-repeated = the argument { $arg } cannot be used multiple times
cli-invalid-utf8 = invalid UTF-8 was detected in one or more arguments
cli-other = { $detail }
cli-try-help = For more information, try `{ $flag }`.

## Start-up (`rse --version`, the config files, rclone and ssh)

startup-keys = in the config file
startup-bookmarks = in the bookmarks file
startup-config-path = setting the rclone config path
startup-configuring = configuring rclone
startup-config-password = rclone config password:
startup-reading-password = reading the password
startup-unlocking = unlocking the rclone config
startup-transfers = setting transfers
startup-reading-config = reading the rclone config: { $error }
startup-reading-encrypted-config = reading the rclone config: { $error } (use `--ask-password` or set `RCLONE_CONFIG_PASS`)
startup-obscuring = obscuring the password
startup-terminal = setting up the terminal
startup-events-closed = event channel closed
startup-still-listing = a listing was still running at exit
version-unknown = unknown ({ $error })
version-rclone = rclone { $running } ({ $backend }; built against { $built })
config-in = in `{ $path }`
config-in-variable = in the environment variable `{ $variable }`
config-on-command-line = on the command line (`--set`)
config-set-needs-equals = `--set` takes `KEY=VALUE`, not `{ $arg }`
keys-unknown-key = unknown key `{ $key }`
keys-unknown-action = `[keys]`: unknown action `{ $name }`
keys-bad-key = `[keys]` `{ $name }`: { $error }
keys-bound-twice = `[keys]`: `{ $key }` is bound to both `{ $first }` and `{ $second }`
rclone-not-installed = rclone not found. Install it first: https://rclone.org/install/
rclone-too-old = `{ $program }` is rclone { $version }; rse needs { $oldest } or newer. Upgrade: https://rclone.org/install/
rclone-not-started = cannot start `{ $program }`: { $error }
backend-embedded = embedded librclone
backend-rcd = `rclone rcd` at { $url }
rcd-unreachable = cannot reach `rclone rcd` at { $url } (is it running?): { $error }
rcd-plain-http = refusing { $url }: plain http would send passwords readable over the network; use https, or http to localhost
rcd-bad-reply = reading reply from rcd: { $error }
rclone-shut-down = rclone has been shut down
rclone-bad-call = invalid rc call: { $error }
rclone-bad-json = invalid JSON from rclone: { $error }
rclone-unexpected-reply = unexpected reply from `{ $method }`: { $error }
rclone-no-jobid = `{ $method }` did not return a `jobid`
ssh-socket-dir = cannot use `{ $dir }` for ssh sockets ({ $error }), so sftp uses rclone's built-in ssh, which checks host keys as ssh is set to
ssh-dir-not-private = exists and is not a directory of this user
ssh-missing = no ssh program: sftp uses rclone's built-in ssh
ssh-cancelled = ssh login cancelled
ssh-timed-out = ssh made no progress logging in for two minutes, apart from waiting for your answers, so the login was given up
ssh-secret-unusable = The `{ $key }` set for `{ $remote }` was not made by `rclone obscure` (it may be plain text), so it cannot be used.
ssh-password-refused = The server refused the `pass` set for `{ $remote }`.
ssh-passphrase-wrong = The `key_file_pass` set for `{ $remote }` does not unlock the key.
passwords-refused = The server refused the remembered password.
passwords-unusable = The remembered password cannot be used: { $error }
passwords-not-saved-before = Last time the password could not be remembered: { $error }
passwords-not-private = `{ $path }` can be read by other users, so rse does not use it; run `chmod 600 { $path }`
passwords-bad-entry = `{ $path }`: the password for `{ $login }` is not obscured the way rclone obscures it ({ $error })
passwords-not-saved = cannot save the password for `{ $login }` in `{ $path }`: { $error }
passwords-no-home = cannot find the home directory
passwords-updating = updating `{ $path }`
passwords-forgotten = Forgot the password for `{ $login }` (in `{ $path }`).
passwords-none-for = no password is remembered for `{ $login }` in `{ $path }`
ssh-host-key = ssh refused the server's host key ({ $reason }); check it, and fix `known_hosts` if the change is expected
rsync-stopped = rsync was stopped; the file it was in the middle of is kept, and the next run picks it up
rsync-not-started = rsync could not be started: { $error }
rsync-exit = rsync failed (exit code { $code })
rsync-signal = rsync was ended by signal { $signal }
host-stopped = stopped before it was done; what was already deleted or moved stays so, and of a copy nothing is kept
host-not-started = the command could not be started: { $error }
host-exit = the command failed (exit code { $code })
host-signal = the command was ended by signal { $signal }
internal-lock = internal lock poisoned

## Key bindings (the help screen), one per action in the keymap

key-switch_pane = Switch between the panes
key-up = Cursor up
key-down = Cursor down
key-page_up = Page up
key-page_down = Page down
key-home = First entry
key-end = Last entry
key-enter = Open directory
key-parent = Parent directory
key-mark = Mark entry and move down
key-mark_all = Mark all / unmark all
key-filter = Filter by name
key-sort = Sort by name, size, time
key-sort_reverse = Reverse the sort order
key-toggle_hidden = Show or hide dot files
key-goto = Go to a path, remote:path or URL
key-remote = Choose a remote from `rclone.conf`, or the local disk, for the pane
key-swap = Swap the panes
key-refresh = Reload the pane
key-copy = Copy to the other pane
key-move = Move to the other pane
key-rename = Rename
key-mkdir = New directory
key-delete = Delete
key-overwrite_mode = Overwrite mode on or off: overwrite existing files without asking
key-queue = Enter or leave the transfer queue
key-terminal_sync = Keep the pane and its terminal in the same directory, or stop: a `cd` in either moves the other (off at first)
key-terminal = Terminal under the pane, in its directory, locally or on a server reached through ssh; in the terminal, back to the panes (it folds to 5 lines). Only exit in the shell closes it
key-focus_left_address = Focus the left address bar
key-focus_left = Focus the left pane
key-focus_right_address = Focus the right address bar
key-focus_right = Focus the right pane
key-focus_queue = Focus the transfer queue
key-error_log = Error log (last 100)
key-settings = Settings: change what the settings file has
key-help = This help
key-bookmarks = Bookmarks of the server each pane is on, under the address bars: Tab or Left and Right change the half, Enter opens, Delete removes one
key-bookmark = Bookmark the pane's address, or take the bookmark away (the star beside the address bar)
key-bookmark_add = Bookmark the pane's address
key-bookmark_delete = Take the pane's address out of the bookmarks
bookmarks-title = Bookmarks
bookmarks-empty = None on this server yet: ☆ beside the address adds one
bookmark-added = Bookmarked `{ $address }`
bookmark-removed = Bookmark taken away: `{ $address }`
bookmark-failed = The bookmarks could not be saved: { $error }
key-command = Type a command (:cd path, :co, :m, :mkdir name, :rename name, :q, or a line number)
key-search = Search forward for a name that has the text typed
key-search_back = Search backward
key-search_next = Next match of the last search
key-search_prev = Previous match of the last search
key-show_hidden = Show dot files
key-hide_hidden = Hide dot files
key-select = Mark the entry under the cursor; :%select marks every entry
key-tag = Mark or unmark the entry under the cursor
vi-count-keys = 1-9…
vi-count = A count before a key: `5j` moves down 5 entries, `5G` or `5gg` goes to the fifth, `3n` to the third match
vi-no-search = No search yet: type `/` and a name
vi-not-found = No name has { $text }
vi-unknown-command = Not a command: `{ $command }`
vi-no-argument = `:{ $command }` takes nothing after it
vi-no-range = Of ranges, rse has only `%` before `select`: `{ $command }` takes none
key-quit = Quit
key-queue_cancel = Queue: cancel the job
key-queue_retry = Queue: retry a failed job, or redo a done one
key-queue_retry_chunked = Queue: retry a failed job in chunks the target puts together
key-queue_clear = Queue: clear finished jobs
