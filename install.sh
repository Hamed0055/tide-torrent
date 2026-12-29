#!/usr/bin/env bash
# Install the extracted Linux release for the current user.
set -euo pipefail
cd -- "$(dirname -- "$(realpath -- "$0")")"
if (($#)); then
	printf 'Usage: bash install.sh\n' >&2
	exit 2
fi
if [[ ! -x ./tide-torrent ]]; then
	printf 'Extract the Linux binary archive first, or use cargo install --locked --path . from source.\n' >&2
	exit 1
fi
if [[ ! -x runtime/bin/aria2c ]] && ! command -v aria2c >/dev/null; then
	printf 'Install aria2 with your package manager first.\n' >&2
	exit 1
fi
version=$(./tide-torrent --version)
if [[ ! $version =~ ^Tide\ ([0-9]+\.[0-9]+\.[0-9]+)\ beta\ ([0-9]+)$ ]]; then
	printf 'Unrecognized Tide build.\n' >&2
	exit 1
fi
app="$HOME/.local/lib/tide-torrent-${BASH_REMATCH[1]}-beta.${BASH_REMATCH[2]}"
if [[ -d runtime ]]; then
	app="$app-portable"
fi
bin="$HOME/.local/bin/tide-torrent"
data=${XDG_DATA_HOME:-$HOME/.local/share}
desktop="$data/applications/tide-torrent.desktop"
if [[ $HOME != /* || $data != /* || $HOME == *[[:cntrl:]]* || $HOME == *['"$%']* || $HOME == *$'\x60'* || $HOME == *$'\x5c'* ]]; then
	printf 'Unsupported desktop installation path.\n' >&2
	exit 1
fi
if [[ -e $bin || -L $bin ]]; then
	if [[ ! -L $bin || $(readlink -- "$bin") != "$HOME"/.local/lib/tide-torrent-*/run.sh ]]; then
		printf 'Existing command left in place: %s\n' "$bin" >&2
		exit 1
	fi
fi
mkdir -p -- "$HOME/.local/bin" "$HOME/.local/lib" "$data/applications"
if [[ -e $app || -L $app ]]; then
	if [[ -L $app ]] || ! cmp -s ./tide-torrent "$app/tide-torrent" || ! cmp -s run.sh "$app/run.sh"; then
		printf 'Existing installation differs: %s\n' "$app" >&2
		exit 1
	fi
else
	stage=$(mktemp -d "$HOME/.local/lib/.tide.XXXXXXXX")
	trap 'rm -rf -- "$stage"' EXIT
	install -m755 tide-torrent run.sh "$stage/"
	install -m644 LICENSE THIRD-PARTY.txt README.md DEVELOPING.md "$stage/"
	if [[ -d runtime ]]; then
		cp -R runtime "$stage/"
	fi
	mv -T -- "$stage" "$app"
	trap - EXIT
fi
tmp=$(mktemp "$data/applications/.tide.XXXXXXXX")
trap 'rm -f -- "$tmp"' EXIT
while IFS= read -r line; do
	case $line in
	Exec=*) printf 'Exec="%s/run.sh" %%U\n' "$app" ;;
	*) printf '%s\n' "$line" ;;
	esac
done <tide-torrent.desktop >"$tmp"
chmod 644 "$tmp"
install -Dm644 tide-torrent.png "$data/icons/hicolor/512x512/apps/tide-torrent.png"
ln -sfnT "$app/run.sh" "$bin"
mv -T -- "$tmp" "$desktop"
trap - EXIT
if command -v update-desktop-database >/dev/null; then
	update-desktop-database "$data/applications" || printf 'Refresh your desktop menu manually.\n' >&2
fi
printf 'Installed %s. Launch Tide from the menu or run "%s".\n' "$version" "$bin"
