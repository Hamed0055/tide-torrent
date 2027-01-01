# Working on Tide

Start with the build and test commands in [README.md](README.md).
The desktop launcher runs the release binary. Use an isolated profile
for manual testing so the test process cannot forward links to a live
Tide instance or resume your real queue.

```sh
sandbox=$(mktemp -d)
display="${WAYLAND_DISPLAY:-wayland-0}"
case "$display" in
    /*) ;;
    *) display="$XDG_RUNTIME_DIR/$display" ;;
esac
XDG_RUNTIME_DIR="$sandbox" XDG_CONFIG_HOME="$sandbox/config" \
    WAYLAND_DISPLAY="$display" HOME="$sandbox" ./run.sh
```

## Where changes belong

| Area | Files under native/ |
| --- | --- |
| Events and batch validation | main.rs |
| Transfer slots, preemption and lookup limits | scheduler.rs |
| Window lifecycle, shortcuts, single instance, tray | desktop.rs, open.rs, tray.rs |
| Filtered queue actions and display state | list.rs |
| Transfer cards and styles | view.rs |
| Queue, bandwidth and discovery preferences | settings.rs |
| Background metadata retrieval and inspection | picker/loader.rs |
| Selection and file indices | picker.rs |
| Individual job preparation, verification and moves | job.rs, verify.rs, storage.rs |
| Shared session, authenticated RPC and progress | engine.rs, rpc.rs, stats.rs |
| One-use fast resume fingerprints and piece maps | resume.rs, engine.rs |
| Queue locking, restore, checkpoints and shutdown | queue.rs |
| Multi-module tests | tests.rs |

## Behaviors to preserve

- Queue records use the Job fields and status strings in main.rs. Keep
  old JSON readable. New persisted fields need defaults or migration
  tests. Keep transient handles out of the file.
- The display label reads one path. It is never a security check.
  Verify all paths before accessing existing files. Keep the final
  no-clobber move even after a successful preflight.
- Run scheduling after processing events, including when a checkpoint
  is already needed. Seeding and paused jobs release download slots.
- A hidden queue needs notifications for backend completion and the
  transition to seeding. Batch status requests on the controller thread.
  Check both cases when changing RPC polling or shutdown handling.
- Keep queue and picker indices stable under filtering, paging and sorting.
  Bulk actions target all matches. The stored file order must never change.
- Route picker actions by their unique ID. A batch may reuse a window after
  the previous job closes. A stale event must never select a different job.
- Keep filesystem syncs on the queue writer and drain it before unlocking.
  Recovered queues are saved synchronously before normal operation resumes.
- Never resume an older recovered queue without user action. Test damaged
  primary and previous files separately.

## Measuring performance

```sh
cargo test --release --locked large_queue_view -- --ignored --nocapture
```

The fixture creates 100 paused transfers with 1,000 file entries each.
Each of five batches prints the mean milliseconds per view construction.
Compare the median across batches on the same machine. This measures the first page (20 cards) in 0.4.0 and all 100 cards in earlier builds. This excludes
layout, painting, disk access and network traffic.

For a separate background comparison, sample the release executable and
all its children in isolated profiles. Measure empty idle, a live download
and a live upload independently. Sum proportional set size (PSS) and
divide the change in total user and system CPU seconds by elapsed time
to measure utilization of one logical core. Match peer throughput and
record whether the tray host is present. Reversing build order helps
identify warm-cache effects.

### Background startup on a rotating disk

With Python 3, a Wayland session, a working tray and `busctl`, run the
following from a source tree with a release binary. Supply a writable
scratch directory and two Tide launchers. The script creates two private
profiles with identical generated payloads and a loopback-only tracker.
It never drops the system page cache. The defaults use 768 MiB of scratch
space. Use `--count`, `--mib` and `--runs` to change the workload.

```sh
python3 bench/startup.py /mnt/HDD/Projects /usr/bin/tide-torrent ./run.sh
```

The socket column measures time to the single-instance listener. The seed
column measures time until the tracker receives a zero-bytes-left announce
from every torrent. Read and write counters come from Linux `/proc/PID/io`
for Tide and its aria2c child, sampled 400 ms after the last announce and
before shutdown. Only fixture payloads are evicted from the page cache
before each run. The first candidate run creates the resume records and
the final run changes one payload timestamp. Both are outside the medians.

## Optional Linux bundle

Start with a clean x86_64 release checkout. Run `./package.sh` first.
Use Debian 12 to build the separate aria2 runtime and provide the older
link libraries. The build script verifies the upstream source checksum.

```sh
mkdir -p target/portable
curl -fL https://github.com/aria2/aria2/releases/download/release-1.37.0/aria2-1.37.0.tar.xz -o target/portable/aria2-1.37.0.tar.xz
docker run --rm -i -v "$PWD/target/portable:/out" debian:bookworm-slim sh -s < native/runtime.sh
./portable.sh
PATH="$PWD/target/portable/runtime/bin:$PATH" cargo test --release --locked -- --include-ignored
```

Rebuild the runtime from current Debian packages for each release. Check
the minimum glibc versions of Tide and the runtime with `readelf -V`.
Test both the native and bundled backends. The runtime directory is
included only in the optional Linux archive.
