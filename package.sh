#!/bin/sh
set -eu
cd "$(dirname "$(realpath "$0")")"
cargo build --release --locked
desktop-file-validate native/tide-torrent.desktop
mkdir -p target/packages
out=$(realpath target/packages)
build=$(mktemp -d "$out/build.XXXXXXXX")
name=tide-torrent-0.3.1
install -Dm755 target/release/tide-torrent run.sh -t "$build/$name"
install -Dm644 README.md DEVELOPING.md native/tide-torrent.desktop native/tide-torrent.png LICENSE -t "$build/$name"
cp native/PKGBUILD "$build/"
cd "$build"
tar -czf "$name.tar.gz" "$name"
cp "$name.tar.gz" "$out/"
if command -v makepkg >/dev/null; then
	makepkg --noconfirm
	cp ./*.pkg.tar.zst "$out/"
fi
printf 'Packages saved in %s\n' "$out"
