# Tide 0.3.1 beta

Tide is a small Rust and Wayland front end to aria2c for downloading and
seeding BitTorrent files. It uses Iced software rendering.

## Try the beta

Tide runs active transfers in one local aria2c session. Its Rust controller
uses an authenticated loopback RPC connection. The session starts on demand
and exits when the queue has no running or paused workers. File selection
and metadata lookup can use separate short-lived aria2c processes.

Quit any running Tide instance, including its tray icon, before launching
the beta. The existing queue, settings, cached metadata, partial files and
paused states use the same locations as 0.2.0. No import is required.
Back up the private configuration directory before testing on real data.
Do not run two versions on the same downloads. To roll back, quit the beta
and launch 0.2.0. Finish or stop any pending **Download all** metadata jobs
first, since 0.2.0 does not recognize that new state.

## Run

Install aria2, Wayland, libxkbcommon, fontconfig, xdg-utils and GNU coreutils.
The portable build includes the compiled app. Extract it and run `./run.sh`.
For a source checkout with Rust installed, run:

```sh
cargo build --release --locked
./run.sh
```

Drop .torrent files into the window, paste magnets or direct .torrent URLs
one per line, or open them with Tide from your desktop. Choose a download
folder and press **Choose files**. The checklist opens in a separate window.
You can still use the main queue while selecting files. Magnets
need a peer with metadata. Check the files you want, or use **Clear** and
pick a few. Press **Download** to start. Closing the checklist or pressing **Cancel** skips that torrent.
For batches, the next torrent appears in the same checklist window.
Missing folders are created automatically.

### Slow magnets

Press **Download all** while the picker is fetching metadata to close
the checklist and queue every file. The existing lookup stays connected
to any peers it has found. You can hide Tide, add another torrent or
stop the pending lookup in the queue. If the lookup fails, retry from
the queue. Tide never switches to downloading everything on a timer.

A magnet still needs a peer with metadata. Download all bypasses the
file list, including the size preview and preflight check for an existing
copy. Unchecked payloads download in an isolated working folder. The final
move still refuses to replace existing data.

Tide remembers confirmed file selections and caches the torrent metadata
with the queue. A BitTorrent piece may span several files. When that happens,
aria2 stores boundary data in a hidden .tide-pieces-* folder alongside the
download for verification and seeding. Keep it while the torrent is active.

Choose the parent folder of existing data to check it against the torrent.
Tide skips verified downloads and seeds them if enabled. Verification
requires the complete file set, even for a partial selection. A conflict
leaves existing data untouched. Choose a separate folder for a fresh copy.

The default seed target is 1:1. Unlimited keeps seeding until stopped.
Peers can see your IP address. A magnet recovered from a damaged torrent
uses the hash in the filename. Only use it if you trust the filename.

Tide starts up to three downloads at a time. Paused transfers and seeds
do not block new downloads. Pause affects only the selected torrent. The queue resumes at startup. Paused, stopped
and failed jobs wait for your action. aria2 may recheck data and reset its
session ratio after a restart. Remove only clears the queue entry.

New downloads use a private working folder under the temporary path
or, by default, under the destination. **Open folder** shows the current
working folder during download and the destination after the move. Existing files are never replaced by the move. Resolve any conflict
and retry. Unfinished data stays in the temporary folder. Tide keeps the
queue, paths and full links under `$XDG_CONFIG_HOME/tide-torrent`
(default `~/.config/tide-torrent`). Keep those files private.

## Background use

Choose **Background** to release the window while downloads and seeding
continue. Click the system tray icon to reopen Tide or use its menu to
quit. Launch Tide again to reopen the queue on desktops without a tray. Closing the main window
with its close button still saves the queue and quits. Finish file selection
before hiding the window.

Use `./run.sh --background` to start hidden in your Wayland session.
Tide shows a window if it needs input or cannot establish its local socket.
When hidden, Tide checks active transfers in one batch every five seconds.
Empty and fully paused queues need no recurring status queries.
Metadata lookups and disk moves use separate completion checks.

## Speed and privacy

**Max** is the default and has no speed cap. **Medium** leaves room for
streaming with limits of 1024 KiB/s down and 128 KiB/s up. **Lite** limits
each torrent to 256 KiB/s down, 32 KiB/s up and 12 peers for gaming.
Both profiles apply per torrent. Adjust rates in Settings to suit your
connection and concurrent transfers. Latency depends on network conditions.
Existing Slow settings migrate to Medium.

Changing effective limits or discovery reconnects the shared session.
Tide may recheck files and reset their session ratios. Paused jobs wait
for Resume. Tide saves these preferences in settings.json beside the queue.

**Limit peer discovery** turns off DHT and peer exchange, including during
magnet metadata lookup. Local discovery is always off. Fewer peers may
be available and trackerless magnets may stall. This does not hide your
IP from peers or trackers. See the [aria2 options](https://aria2.github.io/manual/en/html/aria2c.html)
and [BitTorrent peer protocol](https://www.bittorrent.org/beps/bep_0003.html).

## Beta limitations

The beta accepts torrent metadata files up to 46 MiB via RPC. Each
transfer keeps its own bandwidth cap. A shared backend failure can
interrupt multiple transfers. Use Retry to reconnect failed jobs.
Keep the original torrent files and working folders until transfers
have completed.

## Build and test

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --include-ignored
./package.sh
```

Integration tests use local fixtures and aria2c. Packaging requires
desktop-file-utils and creates a portable archive under target/packages.
On Arch Linux with makepkg installed it also creates a pacman package.

## Keyboard and queue

Press Ctrl+N to expand the add form and focus the link field. Ctrl+Enter
opens file selection. Ctrl+, opens Settings. Escape cancels Settings or
the current file selection. Collapse keeps unfinished input in the window.
Tide opens an existing queue with the form collapsed. Dropping a torrent
or opening one from the desktop expands it again.

See [DEVELOPING.md](DEVELOPING.md) for the module map, isolated test profiles and queue benchmark.
