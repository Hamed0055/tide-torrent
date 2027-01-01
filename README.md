# Tide 0.4.2

Tide is a lightweight Wayland client for downloading and seeding torrents in the background.
Written in Rust, it shares one aria2c process across active transfers.

## Features

- Open magnets, local torrent files and direct links to torrent files.
- Download everything directly or open independent file selection windows.
- Search files by path, sort by size and select matching files.
- Set separate limits for downloads, seeds, total active transfers and metadata lookups.
- Filter transfers by name and status. Pause and resume the whole queue or just the matches.
- Pause, resume and retry transfers. Keep the queue and settings across restarts.
- Resume unchanged torrents quickly after a clean exit. Force a recheck from **Details**.
- Track aggregate speeds, peers, size, progress, ETA and session upload ratio.
- Seed to a target ratio, seed indefinitely or disable seeding.
- Use separate temporary and destination folders. Check existing files and prevent overwrites.
- Switch between Max, Medium and Lite limits without restarting transfers.
- Run in the system tray and optionally limit peer discovery.

## Install

Choose one method. Local builds are in `target/packages/`. Published packages
are on the [releases page](https://github.com/Hamed0055/tide-torrent/releases).
To verify downloaded packages, save `SHA256SUMS` alongside them and run
`sha256sum --check --ignore-missing SHA256SUMS`.

All builds need a Wayland session and a readable system font. Tide uses
your desktop's monospace font, with a generic monospace fallback.
Run `fc-match monospace` to see the current selection.

### Arch Linux (x86_64)

Use this native package on Arch and its rolling derivatives. Pacman manages
aria2 and the desktop libraries. The portable runtime is excluded.

```sh
sudo pacman -U ./tide-torrent-0.4.2-1-x86_64.pkg.tar.zst
```

### Portable Linux with Bash (x86_64, glibc 2.36 or newer)

This download includes aria2c, its networking libraries, Wayland client
libraries and libxkbcommon. Standard system desktop libraries take priority.
Use it on a desktop with Bash, GNU coreutils,
libgcc, trusted CA certificates and system fonts. Install xdg-utils for
**Open folder**. The included libraries update with the portable package.

```sh
tar -xzf tide-torrent-0.4.2-linux-x86_64.tar.gz
cd tide-torrent-0.4.2
bash install.sh
```

The installer adds a menu entry and `~/.local/bin/tide-torrent` for your user.
To run without installing, use `./run.sh` in the extracted folder.
The smaller `tide-torrent-0.4.2.tar.gz` uses the same commands with its
own filename. It targets glibc 2.43 or newer and uses system dependencies.
Extract each archive in a separate directory.

### Rust with Cargo

Install aria2, Wayland, libxkbcommon, fontconfig, xdg-utils, GNU coreutils,
a C toolchain and current stable Rust.
From the 0.4.2 source checkout, run the following command.

```sh
cargo install --locked --path .
```

Alternatively, extract the release's Cargo source package in a clean directory.

```sh
tar -xzf tide-torrent-0.4.2.crate
cargo install --locked --path ./tide-torrent-0.4.2
```

Cargo installs the command only. Run `tide-torrent --version` to check the
version and `tide-torrent` to open the client. From a source checkout you can
also run `cargo build --release --locked` followed by `./run.sh`.

## Legal disclaimer

Use Tide only for content you have the right to download and share.
BitTorrent can upload pieces while you download, even with seeding disabled.
You are responsible for following applicable copyright laws and license terms.
Tide does not provide or endorse pirated content. Peers can see your IP address.

## License

Tide 0.4.2 is distributed under the [MIT License](LICENSE).
Third-party components retain their own licenses. The binary packages include
third-party notices. The portable archive includes the separate GPL-licensed
aria2c executable, its source, build script and license under `runtime/`.

## Upgrading

Quit any running Tide instance, including its tray icon, before launching
0.4.2. The existing queue, settings, cached metadata, partial files and
paused states use the same locations as 0.2.0 through 0.4.1. No import is required.
Back up the private configuration directory before testing on real data.
Do not run two versions on the same downloads. To roll back, quit 0.4.2
and launch [0.4.1](https://github.com/Hamed0055/tide-torrent/releases/tag/v0.4.1).
You can also use [0.4.0](https://github.com/Hamed0055/tide-torrent/releases/tag/v0.4.0).
Older versions ignore the new queue limits. Keep a backup of settings.json
if you plan to edit settings in an older version.

The earlier [0.3.2 beta 3](https://github.com/Hamed0055/tide-torrent/releases/tag/v0.3.2-beta.3) is also available.
To build that specific fallback from source, use the pinned tag.

```sh
cargo install --locked --git https://github.com/Hamed0055/tide-torrent.git --tag v0.3.2-beta.3 tide-torrent
```

For a rollback to 0.2.0 only, finish or stop any pending **Download all** metadata jobs
first, since 0.2.0 does not recognize that new state.

## Using Tide

Drop .torrent files into the window, paste magnets or direct .torrent URLs
one per line, or open them with Tide from your desktop. Choose a download
folder. Tide creates missing folders automatically.

- **Download all** queues every file from each input without opening a checklist.
  Tide looks for existing data before starting a new download.
- **Choose files** opens a separate checklist. Select files and press
  **Download**. Closing the window or pressing **Cancel** skips that torrent.

While a magnet is waiting for peers, return to the main window, paste another
link and press **Choose files** again. Each submission gets its own window.
A group of links pasted together shares one window and advances one at a
time. **Show files** brings an open checklist back into view. Ctrl+N from a
checklist requests focus for the main window so you can add another link.

### Finding files

Press Ctrl+F in **Choose files** and search for a folder, filename or
extension. **Largest first** changes the display order. File selection always
uses the original torrent indices. **Select matches** and **Clear matches**
leave hidden files unchanged. **Only matches** deselects everything else.
These actions cover all matching pages. The count and size at the bottom
include all selected files, even those outside the search results.
A page contains up to 100 files.

### Managing the queue

Ctrl+F in the main window focuses search. Combine a name with a status
filter, then use **Pause matches** or **Resume matches** to control all
matching transfers across pages. Reset or Escape clears the filters.
Without filters, the buttons apply to the entire queue. Stopped and failed
jobs require Retry. Disk moves and verification continue until finished.
Only 20 cards are displayed per page.

**Details** shows the destination, working folder when present, selected
file totals when available and uploaded bytes for the current aria2 session.
The session ratio divides uploaded bytes by total transfer size. The speed
summary covers the entire queue even while filtering.

### Queue limits

Open **Settings** and edit **Queue**. Changes apply when you save.

| Setting | Default | Effect |
| --- | --- | --- |
| Downloads | 3 | Limits simultaneous downloads, including verification and moves. |
| Seeding uploads | Unlimited | Limits completed torrents seeding at once. A downloading torrent can still upload pieces. |
| Total active | Unlimited | Caps downloads and seeds together. Downloads take priority. |
| Metadata lookups | 3 | Allows 1 to 8 simultaneous lookups across checklists and direct downloads. |

Enter 1 to 1000 for the first three limits or clear a field for unlimited.
The shared backend has a ceiling of 1000 active transfers. Lower limits
queue excess transfers. They resume as slots open. Manually paused jobs
stay paused. Disk checks and moves already in progress finish normally.
Lowering the lookup limit can restart excess lookups later.

### Queue recovery

Tide keeps the previous saved queue in `queue.previous.json` beside
`queue.json`. If the queue cannot be parsed, Tide saves the damaged file
and recovers from a readable previous copy. Review the recovered entries
before resuming. Transfers that were running or waiting return paused.
If neither copy parses, Tide leaves the files intact and reports an error.
Backups contain private torrent links. They do not contain downloaded data.

### Slow magnets

A magnet needs a peer with metadata. Press **Download all** in a waiting
checklist to queue every file and keep the lookup running in the background.
Once a slot opens, waiting links start automatically. You can add another
torrent or stop the pending lookup in the queue. If a lookup fails, retry it
from the queue. Tide never switches to downloading everything on a timer.

The shortcut inside a waiting checklist can skip file inspection, including
the size preview and the check for an existing copy. Tide downloads into an
isolated working folder and refuses to overwrite files at the destination.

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

### Fast resume and verification

The first launch after upgrading performs a normal integrity check. Quit
Tide normally to save progress for the next launch. Tide keeps the queue
and settings in JSON. A disposable `resume.json` beside the queue records
fingerprints for eligible transfers. Keep the matching `.aria2` files beside
your downloads, including completed seeds.

On restart Tide compares torrent metadata, selections, paths and file
attributes with the saved fingerprints. Unchanged transfers can reuse
aria2's piece maps. A changed or missing file, an interrupted check or an
unclean exit falls back to normal verification. This shortcut assumes
Tide has exclusive use of its working files. It cannot detect silent disk
corruption that leaves file attributes unchanged.

Open **Details** and choose **Force recheck** to verify a torrent from disk.
Active transfers continue after checking and can download missing pieces.
Paused, stopped and finished transfers get a read-only check and stay
inactive. Failed jobs wait for your action. aria2 may reset its session
ratio after a restart. **Remove** only clears the queue entry.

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
Tide checks transfers every second while focused and every five seconds
when unfocused. In the tray it checks every five seconds during downloads,
or every 15 seconds if all active transfers are seeding. Reopening the
window requests fresh stats immediately.
Empty and fully paused queues need no recurring status queries.
Metadata workers notify Tide when a file list is ready. Disk moves use separate completion checks.

## Speed and privacy

**Max** is the default and has no speed cap. **Medium** leaves room for
streaming with limits of 1024 KiB/s down and 128 KiB/s up. **Lite** limits
each torrent to 256 KiB/s down, 32 KiB/s up and 12 peers for gaming.
Both profiles apply per torrent. Adjust rates in Settings to suit your
connection and concurrent transfers. Latency depends on network conditions.
Existing Slow settings migrate to Medium.

Speed changes apply to running and paused transfers through aria2 RPC.
Changing peer discovery reconnects the shared session.
Tide may recheck files and reset their session ratios. Paused jobs wait
for Resume. Tide saves these preferences in settings.json beside the queue.

**Limit peer discovery** turns off DHT and peer exchange, including during
magnet metadata lookup. Local discovery is always off. Fewer peers may
be available and trackerless magnets may stall. This does not hide your
IP from peers or trackers. See the [aria2 options](https://aria2.github.io/manual/en/html/aria2c.html)
and [BitTorrent peer protocol](https://www.bittorrent.org/beps/bep_0003.html).

## Limitations

Tide accepts torrent metadata files up to 46 MiB via RPC. Each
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

Integration tests use local fixtures and aria2c. Packaging requires Python 3 and desktop-file-utils. It writes the Linux
archive, Cargo source package and SHA256SUMS to `target/packages/`.
On x86_64 Arch Linux with makepkg installed it also builds a pacman package.

## Keyboard and queue

Press Ctrl+N to expand the add form and focus the link field. Ctrl+Enter
opens file selection. Ctrl+, opens Settings. Escape cancels Settings or
the current file selection. Collapse keeps unfinished input in the window.
Tide opens an existing queue with the form collapsed. Dropping a torrent
or opening one from the desktop expands it again.

See [DEVELOPING.md](DEVELOPING.md) for the module map, isolated test profiles and queue benchmark.
