#!/bin/sh
# QEMU for the Direct line's VMs on Windows (tools/build_qemu.py runs this in debian:trixie): one static
# qemu-system-x86_64.exe with only what native/core/src/bypass/qemu.rs starts, and the three firmware files it reads.
#   /src: the sources, checked already (read-only)   /recipe: this folder   /out: qemu-system-x86_64.exe, share/
set -e
HOST=x86_64-w64-mingw32
P=/build/prefix
if ! command -v $HOST-gcc-posix >/dev/null; then
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends gcc-mingw-w64-x86-64-posix g++-mingw-w64-x86-64-posix \
        binutils-mingw-w64-x86-64 gcc libc6-dev meson ninja-build python3-venv python3-pip python3-wheel python3-setuptools pkgconf flex bison make patch bzip2 xz-utils \
        >/dev/null
fi
rm -rf /build && mkdir -p /build $P && cd /build

cat > cross.ini <<END
[binaries]
c = '$HOST-gcc-posix'
cpp = '$HOST-g++-posix'
ar = '$HOST-ar'
strip = '$HOST-strip'
windres = '$HOST-windres'
pkg-config = 'pkgconf'
[properties]
pkg_config_libdir = '$P/lib/pkgconfig'
[host_machine]
system = 'windows'
cpu_family = 'x86_64'
cpu = 'x86_64'
endian = 'little'
END
setup() { meson setup "$@" --cross-file /build/cross.ini --prefix $P --libdir lib --buildtype release \
    --default-library static --wrap-mode nodownload >meson.log 2>&1 || { tail -40 meson.log; exit 1; }; }

# glib, with the libraries it brings along (libffi, pcre2, proxy-libintl, zlib) from its own wraps
tar xf /src/glib-*.tar.xz && cd glib-*/
mkdir -p subprojects/packagecache
cp /src/wrap/* subprojects/packagecache/
setup _b -Dtests=false -Dintrospection=disabled -Dman-pages=disabled -Ddocumentation=false \
    -Dglib_debug=disabled -Dsysprof=disabled --force-fallback-for=libffi,pcre2,intl,zlib
ninja -C _b install >ninja.log 2>&1 || { tail -40 ninja.log; exit 1; }
cd ..

tar xf /src/libslirp-*.tar.gz && cd libslirp-*/
# (it asks for iconv for a static glib's sake, but glib on Windows has its own)
sed -i "/dependency('iconv'/d" meson.build
setup _b
ninja -C _b install >ninja.log 2>&1 || { tail -40 ninja.log; exit 1; }
cd ..

tar xf /src/qemu-*.tar.xz && cd qemu-*/
cp /recipe/devices.mak configs/devices/x86_64-softmmu/routedock.mak
mkdir _b && cd _b
# (Debian names the compiler after its thread model; QEMU looks for the plain name)
PKG_CONFIG_LIBDIR=$P/lib/pkgconfig PKG_CONFIG=pkgconf ../configure --cross-prefix=$HOST- \
    --cc=$HOST-gcc-posix --cxx=$HOST-g++-posix --host-cc=gcc --static \
    --target-list=x86_64-softmmu --without-default-features --without-default-devices \
    --with-devices-x86_64=routedock --enable-system --enable-tcg --enable-whpx --enable-slirp \
    --disable-fdt --disable-dsound --disable-download --disable-tools --disable-docs --disable-guest-agent --disable-werror --disable-debug-info \
    --extra-cflags="-I/src/include -DLIBSLIRP_STATIC" --with-pkgversion=RouteDock >configure.log 2>&1 || { tail -40 configure.log; tail -60 meson-logs/meson-log.txt 2>/dev/null; exit 1; }
ninja qemu-system-x86_64.exe >ninja.log 2>&1 || { tail -40 ninja.log; exit 1; }
rm -rf /out/share && mkdir -p /out/share
$HOST-strip -o /out/qemu-system-x86_64.exe qemu-system-x86_64.exe
for f in bios-256k.bin kvmvapic.bin linuxboot_dma.bin; do cp ../pc-bios/$f /out/share/; done
$HOST-objdump -p /out/qemu-system-x86_64.exe | sed -n 's/.*DLL Name: //p' | sort >/out/imports.txt
rm -rf /out/licenses && mkdir -p /out/licenses
lic() { cp "$1" "/out/licenses/$2"; }
lic ../LICENSE QEMU.txt
lic ../COPYING QEMU-GPL-2.0.txt
lic ../COPYING.LIB QEMU-LGPL-2.1.txt
lic ../roms/seabios/COPYING SeaBIOS-GPL-3.0.txt
lic ../roms/seabios/COPYING.LESSER SeaBIOS-LGPL-3.0.txt
cd /build
lic glib-*/COPYING GLib-LGPL-2.1.txt
lic libslirp-*/COPYRIGHT libslirp.txt
lic glib-*/subprojects/proxy-libintl-*/COPYING proxy-libintl-LGPL-2.0.txt
lic glib-*/subprojects/libffi-*/LICENSE libffi.txt
lic glib-*/subprojects/pcre2-*/LICENCE.md PCRE2.txt
lic glib-*/subprojects/zlib-*/LICENSE zlib.txt
lic /usr/share/doc/mingw-w64-common/copyright mingw-w64.txt
lic /usr/share/doc/gcc-mingw-w64-base/copyright GCC-runtime.txt
sed -n '/^  *[A-Za-z].*: YES/p' /build/qemu-*/_b/configure.log | sort -u >/out/features.txt
ls -l /out /out/share
