#!/bin/sh
set -eu
base=$(dirname "$(realpath "$0")")
binary="$base/tide-torrent"
if [ ! -x "$binary" ]; then
	binary="$base/target/release/tide-torrent"
fi
if [ ! -x "$binary" ]; then
	printf '%s\n' 'Tide executable missing. Build with cargo build --release --locked or extract the complete portable package.' >&2
	exit 1
fi
if [ -x "$base/runtime/bin/aria2c" ]; then
	export PATH="$base/runtime/bin:$PATH"
fi
# One event loop worker is enough. A dedicated thread handles shared aria2 RPC.
export TOKIO_WORKER_THREADS="${TOKIO_WORKER_THREADS:-1}"
exec "$binary" "$@"
