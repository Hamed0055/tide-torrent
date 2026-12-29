"""Collect notices for the locked crates used by the Linux binary."""
import json
import subprocess
from collections import defaultdict
from pathlib import Path


def cargo(*args):
    return subprocess.check_output(["cargo", *args, "--offline", "--locked"], text=True)


target = subprocess.check_output(["rustc", "-vV"], text=True).split("host: ")[1].split()[0]
packages = json.loads(cargo("metadata", "--format-version=1", "--filter-platform", target))["packages"]
used = {tuple(line.split()[:2]) for line in cargo("tree", "--prefix", "none").splitlines()}
notices = defaultdict(list)
for package in packages:
    name, version = package["name"], "v" + package["version"]
    if not package["source"] or (name, version) not in used:
        continue
    root = Path(package["manifest_path"]).parent
    files = [f for f in root.iterdir() if f.is_file() and
             f.name.lower().startswith(("license", "licence", "copying", "notice", "unlicense"))]
    if not files and name.startswith("iced_"):
        continue  # These crates share the main iced license.
    if not files:
        raise SystemExit(f"Missing notices for {name} {version}")
    for path in sorted(files):
        notices[path.read_text().strip()].append(f"{name} {version}")

print("Third-party notices for Tide. The iced license covers its iced_* crates.")
print("\nFira Sans\n", Path("native/FiraSans-OFL.txt").read_text())
for body, crates in notices.items():
    print("\n", ", ".join(crates), "\n\n", body, sep="")
