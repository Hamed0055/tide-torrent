#!/bin/sh
# Optional companion to package.sh. Does not change the native packages.
set -eu
cd "$(dirname "$(realpath "$0")")"
out=$(realpath target/packages)
work=$(realpath target/portable)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
name=tide-torrent-$version
archive=$name-linux-x86_64.tar.gz
test -x "$work/runtime/bin/aria2c"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
tar xzf "$out/$name.tar.gz" -C "$stage"
# The ELF loader expands $ORIGIN at runtime.
# shellcheck disable=SC2016
cargo rustc --release --locked -- -L "native=$work/link" \
	-C 'link-arg=-Wl,--disable-new-dtags,-rpath,/usr/lib64:/usr/lib/x86_64-linux-gnu:/usr/lib:$ORIGIN/runtime/desktop'
cp "${CARGO_TARGET_DIR:-target}/release/tide-torrent" "$stage/$name/"
cp -R "$work/runtime" "$stage/$name/"
cp native/runtime.sh "$stage/$name/runtime/"
tar --owner=0 --group=0 -czf "$out/$archive" -C "$stage" "$name"
(
	cd "$out"
	sed -i "/  $archive$/d" SHA256SUMS
	sha256sum "$archive" >>SHA256SUMS
)
cargo build --release --locked
