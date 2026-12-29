#!/bin/sh
# Run inside a fresh Debian 12 amd64 build container with /out mounted.
set -eu
cd /out
echo '60a420ad7085eb616cb6e2bdf0a7206d68ff3d37fb5a956dc44242eb2f79b66b  aria2-1.37.0.tar.xz' | sha256sum -c -
if [ ! -x /tmp/aria2-1.37.0/src/aria2c ]; then
	apt-get update
	apt-get install -y --no-install-recommends build-essential pkg-config libssl-dev \
		libexpat1-dev libc-ares-dev zlib1g-dev libwayland-client0 libwayland-cursor0 \
		libxkbcommon0 ca-certificates
	cd /tmp
	tar xf /out/aria2-1.37.0.tar.xz
	cd aria2-1.37.0
	./configure CXXFLAGS="-Os -g0" --disable-nls --without-gnutls --without-libssh2 \
		--without-sqlite3 --without-libxml2 --without-libgmp \
		--with-ca-bundle=/etc/ssl/certs/ca-certificates.crt
	make -j8 -C deps
	make -j8 -C src LDFLAGS=-static-libstdc++
	strip src/aria2c
fi
cd /out
mkdir -p link runtime/desktop runtime/engine runtime/licenses runtime/bin
libs=/usr/lib/x86_64-linux-gnu
for lib in m c; do
	cp -L "$libs/lib$lib.so.6" "link/lib$lib.so"
done
for lib in libwayland-client.so.0 libwayland-cursor.so.0 libxkbcommon.so.0 libffi.so.8; do
	cp -L "$libs/$lib" runtime/desktop/
done
for lib in libcrypto.so.3 libssl.so.3 libcares.so.2 libexpat.so.1 libz.so.1; do
	cp -L "$libs/$lib" runtime/engine/
done
cp "$libs/ossl-modules/legacy.so" runtime/engine/
for pkg in libwayland-client0 libwayland-cursor0 libxkbcommon0 libffi8 libssl3 libc-ares2 libexpat1 zlib1g; do
	cp "/usr/share/doc/$pkg/copyright" "runtime/licenses/$pkg.txt"
done
cp /usr/share/common-licenses/Apache-2.0 runtime/licenses/
cp /tmp/aria2-1.37.0/src/aria2c runtime/engine/
cp /tmp/aria2-1.37.0/COPYING runtime/licenses/aria2.txt
cp /tmp/aria2-1.37.0/deps/wslay/COPYING runtime/licenses/wslay.txt
cp aria2-1.37.0.tar.xz runtime/
cat >runtime/bin/aria2c <<'WRAPPER'
#!/bin/sh
set -eu
engine=$(dirname "$(realpath "$0")")/../engine
export LD_LIBRARY_PATH="$engine"
export OPENSSL_MODULES="$engine"
if [ ! -f /etc/ssl/certs/ca-certificates.crt ] && [ -f /etc/pki/tls/certs/ca-bundle.crt ]; then
	set -- --ca-certificate=/etc/pki/tls/certs/ca-bundle.crt "$@"
fi
exec "$engine/aria2c" "$@"
WRAPPER
chmod +x runtime/bin/aria2c
runtime/bin/aria2c --version
