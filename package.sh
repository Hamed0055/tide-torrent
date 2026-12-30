#!/bin/sh
set -eu
cd "$(dirname "$(realpath "$0")")"
cargo build --release --locked
desktop-file-validate native/tide-torrent.desktop
mkdir -p target/packages
out=$(realpath target/packages)
build=$(mktemp -d "/tmp/tide-package.XXXXXXXX")
trap 'rm -rf -- "$build"' EXIT
target=${CARGO_TARGET_DIR:-target}
version=$("$target/release/tide-torrent" --version | cut -d' ' -f2)
name=tide-torrent-$version
install -Dm755 "$target/release/tide-torrent" run.sh install.sh -t "$build/$name"
install -Dm644 README.md DEVELOPING.md native/tide-torrent.desktop native/tide-torrent.png LICENSE -t "$build/$name"
python3 native/notices.py >"$build/$name/THIRD-PARTY.txt"
cp native/PKGBUILD "$build/"
cargo package --locked --no-verify
cp "$target/package/$name.crate" "$build/"
cd "$build"
tar --owner=0 --group=0 -czf "$name.tar.gz" "$name"
set -- "$name.tar.gz" "$name.crate"
if command -v makepkg >/dev/null && [ "$(uname -m)" = x86_64 ]; then
	TIDE_SHA256=$(sha256sum "$name.tar.gz" | cut -d' ' -f1)
	export TIDE_SHA256
	makepkg --noconfirm
	set -- "$@" "$name"-*.pkg.tar.zst
fi
sha256sum "$@" >SHA256SUMS
cp "$@" SHA256SUMS "$out/"
printf 'Packages saved in %s\n' "$out"
