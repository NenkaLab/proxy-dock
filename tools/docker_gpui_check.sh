#!/bin/sh
# Checks the GPUI trial (native/gpui-proto) for the other systems in Docker, from Windows:
#     docker run --rm -v "<repo>:/src" -v proxydock-cargo:/usr/local/cargo/registry \
#         -v proxydock-gpui-target:/target -e CARGO_TARGET_DIR=/target rust:bookworm sh /src/tools/docker_gpui_check.sh
# Linux: clippy and the tests. macOS: clippy only (its types and lints): C code and the shaders are replaced by empty
# files and nothing is linked, so it says nothing about how it runs.
# (To look at the window in a container: Mesa 25 of bookworm-backports; with bookworm's own Mesa 22 the software
# driver shows an X11 window black.)
set -e
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends pkg-config libfontconfig1-dev libfreetype-dev libxkbcommon-dev \
    libxkbcommon-x11-dev libwayland-dev libxcb1-dev libx11-xcb-dev >/dev/null
cd /src/native/gpui-proto

cargo clippy --all-targets -- -D warnings
cargo test

mac=aarch64-apple-darwin
rustup target add $mac
fake=$(mktemp -d)
# (both make the empty file they are asked for: the compiler's -o, the archiver's .a)
cat > "$fake/cc" <<'F'
#!/bin/sh
while [ $# -gt 0 ]; do [ "$1" = -o ] && : > "$2"; shift; done
F
cat > "$fake/ar" <<'F'
#!/bin/sh
for a in "$@"; do case "$a" in *.a) : > "$a" ;; esac; done
F
chmod +x "$fake/cc" "$fake/ar"
export CC_aarch64_apple_darwin="$fake/cc" CXX_aarch64_apple_darwin="$fake/cc" AR_aarch64_apple_darwin="$fake/ar" SDKROOT="$fake"
# (GPUI's shaders are built only on a Mac: an empty file stands for them, once its folder is there)
cargo check --target $mac 2>/dev/null || true
for d in "$CARGO_TARGET_DIR"/$mac/debug/build/gpui_platform_apple*/*/out "$CARGO_TARGET_DIR"/$mac/debug/build/gpui_platform_apple-*/out; do
    [ -d "$d" ] && : > "$d/shaders.metallib"
done
cargo clippy --target $mac --all-targets -- -D warnings
echo "gpui checks passed"
