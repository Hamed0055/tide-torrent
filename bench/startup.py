"""Cold payload startup benchmark. Requires Linux, Wayland, a tray and busctl."""
import argparse
import hashlib
import http.server
import json
import os
from pathlib import Path
import re
import statistics
import subprocess as sp
import tempfile
import threading
import time
import urllib.parse

MIB = 1024**2


class Tracker(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        args = urllib.parse.parse_qs(urllib.parse.urlsplit(self.path).query,
                                     encoding="latin1")
        if args.get("left") == ["0"] and args.get("event") != ["stopped"]:
            self.server.ready.setdefault(args["info_hash"][0], time.monotonic())
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b"d8:intervali3600e5:peers0:e")

    def log_message(self, *args):
        pass


def fixture(root, count, size, port):
    config = root / "tide-torrent"
    config.mkdir(parents=True)
    (config / "settings.json").write_text('{"limited":true}')
    tracker = f"http://127.0.0.1:{port}/announce"
    jobs = []
    payloads = []
    for i in range(count):
        name = f"sample-{i}.bin"
        piece = hashlib.shake_256(name.encode()).digest(MIB)
        payload = root / name
        with payload.open("wb") as f:
            for _ in range(size):
                f.write(piece)
            f.flush()
            os.fsync(f.fileno())
        payloads.append(payload)
        meta = config / (name + ".torrent")
        info = (f"d6:lengthi{MIB * size}e4:name{len(name)}:{name}"
                f"12:piece lengthi{MIB}e6:pieces{20 * size}:").encode()
        info += hashlib.sha1(piece).digest() * size + b"7:privatei1ee"
        meta.write_bytes(f"d8:announce{len(tracker)}:{tracker}4:info".encode() + info + b"e")
        jobs.append(dict(link=str(meta), dir=str(root), temp="", stage=None,
                         seed="Unlimited", status="Running", detail="", reseed=True,
                         stats=dict(pct=100, size="", down="", up="", peers="", eta="", seed=True),
                         all_files=True, plan=dict(metadata=str(meta), indices="", skipped=[],
                                                  files=[] if i % 2 else [[name, MIB * size]])))
    (config / "queue.json").write_text(json.dumps(jobs))
    return payloads


def quit_tray(pid):
    menu = ["busctl", "--user", "--", "call", f"org.kde.StatusNotifierItem-{pid}-1",
            "/MenuBar", "com.canonical.dbusmenu"]
    data = sp.check_output(menu + ["GetLayout", "iias", "0", "-1", "0"], text=True)
    item, = re.findall(r'\(ia\{sv\}av\) (\d+) [^()]*?"Quit Tide"', data)
    sp.run(menu + ["Event", "isvu", item, "clicked", "s", "", "0"], check=True)


def io_totals(pid):
    paths = [Path("/proc") / str(pid)]
    for task in (paths[0] / "task").iterdir():
        for child in (task / "children").read_text().split():
            path = Path("/proc") / child
            if (path / "comm").read_text().strip() == "aria2c":
                paths.append(path)
    assert len(paths) == 2, "Expected one Tide and one aria2c"
    rows = [dict(line.split(": ") for line in (path / "io").read_text().splitlines())
            for path in paths]
    return [sum(int(row[k]) for row in rows) / MIB for k in ("read_bytes", "write_bytes")]


def measure(binary, payloads, tracker):
    root = payloads[0].parent
    for path in payloads:
        with path.open("rb") as f:
            os.posix_fadvise(f.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
    tracker.ready = {}
    display = Path(os.environ["XDG_RUNTIME_DIR"]) / os.environ["WAYLAND_DISPLAY"]
    with tempfile.TemporaryDirectory() as runtime:
        env = dict(os.environ, HOME=str(root), XDG_RUNTIME_DIR=runtime,
                   XDG_CONFIG_HOME=str(root), TOKIO_WORKER_THREADS="1",
                   WAYLAND_DISPLAY=str(display), NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
        start = time.monotonic()
        proc = sp.Popen([binary, "--background"], env=env)
        try:
            socket = Path(runtime) / "tide-torrent.sock"
            while not socket.exists():
                if proc.poll() is not None or time.monotonic() - start > 15:
                    raise RuntimeError("No application socket")
                time.sleep(.001)
            boot = time.monotonic() - start
            while len(tracker.ready) < len(payloads):
                if proc.poll() is not None or time.monotonic() - start > 120:
                    raise RuntimeError(f"Only {len(tracker.ready)} seeds ready")
                time.sleep(.005)
            seeds = max(tracker.ready.values()) - start
            # Allow the tray service to register before reading counters and quitting.
            time.sleep(.4)
            reads, writes = io_totals(proc.pid)
            quit_tray(proc.pid)
            assert proc.wait(timeout=20) == 0
            return boot, seeds, reads, writes
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="parent for temporary fixture data")
    parser.add_argument("old", type=Path)
    parser.add_argument("new", type=Path)
    parser.add_argument("--count", type=int, default=4)
    parser.add_argument("--mib", type=int, default=96, help="per torrent")
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    print(f"{args.count} x {args.mib} MiB; median of {args.runs} paired trials")
    print("version, socket_s, all_seeds_s, disk_read_MiB, disk_write_MiB")
    with tempfile.TemporaryDirectory(dir=args.directory.resolve()) as tmp, \
            http.server.HTTPServer(("127.0.0.1", 0), Tracker) as tracker:
        threading.Thread(target=tracker.serve_forever, daemon=True).start()
        # Separate profiles prevent one version removing the other's piece maps.
        profiles = [fixture(Path(tmp) / name, args.count, args.mib, tracker.server_port)
                    for name in ("baseline", "candidate")]
        versions = [args.old.resolve(), args.new.resolve()]
        labels = [sp.check_output([v, "--version"], text=True).strip() for v in versions]
        results = [[], []]

        def trial(index, label):
            row = measure(versions[index], profiles[index], tracker)
            print(label, *(f"{x:.4f}" for x in row), sep=", ", flush=True)
            return row

        trial(1, labels[1] + " first")
        for i in range(args.runs):
            for k in ([0, 1] if i % 2 == 0 else [1, 0]):
                results[k].append(trial(k, labels[k]))
        for label, rows in zip(labels, results):
            print(label + " median", *(f"{statistics.median(x):.4f}" for x in zip(*rows)), sep=", ")
        root = profiles[1][0].parent
        maps = [root / "tide-torrent/resume.json", *root.glob("*.aria2")]
        print("Resume storage:", sum(p.stat().st_size for p in maps), "bytes in", len(maps), "files")
        profiles[1][0].touch()
        trial(1, labels[1] + " one changed")
        tracker.shutdown()


if __name__ == "__main__":
    main()
