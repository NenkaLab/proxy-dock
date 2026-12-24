"""Build QEMU for the Direct line on Windows, from source. Needs Docker.

    python tools/build_qemu.py [--sources]     (--sources: only fetch and check the sources)

  -> dist/bypass/routedock-qemu-x64.zip      qemu-system-x86_64.exe (one static program with only what the VM needs),
                                             its firmware (share/) and the licenses
  -> dist/bypass/routedock-qemu-source.zip   the complete source of it: the archives below as their projects publish
                                             them, and the build script

QEMU is under the GPL v2: who gets the program must be able to get its source from the same place, so a release always
carries both. The sources are kept in dist/qemu/src and fetched only when they are not there; each must have the hash
given here (QEMU's was also checked against its maintainer's signature when it was put here: do the same with a new
version). The build itself is native/qemu/build.sh.
"""
import argparse
import os
import shutil
import subprocess
import sys
import time
import urllib.request
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from build_bypass_image import OUT, ROOT, sha256, write_sha  # noqa: E402

QEMU = "11.2.0"
RECIPE = os.path.join(ROOT, "native", "qemu")
WORK = os.path.join(ROOT, "dist", "qemu")
IMAGE = "debian:trixie"
MINGW = "https://raw.githubusercontent.com/mingw-w64/mingw-w64/v14.0.0/mingw-w64-headers/include"
WRAPDB = "https://github.com/mesonbuild/wrapdb/releases/download"
# file (wrap/: what glib's own build looks for, under the names and hashes in its subprojects/*.wrap) -> url, SHA-256
SOURCES = {
    f"qemu-{QEMU}.tar.xz": (
        f"https://download.qemu.org/qemu-{QEMU}.tar.xz",
        "baae6eac4a6dbeffaff194e23f0fe7f72514480071bb2d0f0e9b70c3b4aaded5"),
    "glib-2.90.3.tar.xz": (
        "https://download.gnome.org/sources/glib/2.90/glib-2.90.3.tar.xz",
        "03210c169b2e5f122fd7e12070c7423f4fbf9139cecdeb9c6a11ef4d46773574"),
    "libslirp-v4.9.9.tar.gz": (
        "https://gitlab.freedesktop.org/slirp/libslirp/-/archive/v4.9.9/libslirp-v4.9.9.tar.gz",
        "687025a9920bbb2ac22359b7fba0a29f445d2707d40e3177b1c4609f5cadf2e3"),
    "wrap/libffi-3.5.2.tar.gz": (
        "https://github.com/libffi/libffi/releases/download/v3.5.2/libffi-3.5.2.tar.gz",
        "f3a3082a23b37c293a4fcd1053147b371f2ff91fa7ea1b2a52e335676bac82dc"),
    "wrap/libffi_3.5.2-1_patch.zip": (
        "https://wrapdb.mesonbuild.com/v2/libffi_3.5.2-1/get_patch",
        "1ee3035d92e4df3541d0b2b8d192d2fa183b46e4a3d68c00d8f71ede354bee74"),
    "wrap/pcre2-10.46.tar.bz2": (
        "https://github.com/PCRE2Project/pcre2/releases/download/pcre2-10.46/pcre2-10.46.tar.bz2",
        "15fbc5aba6beee0b17aecb04602ae39432393aba1ebd8e39b7cabf7db883299f"),
    "wrap/pcre2_10.46-1_patch.zip": (
        "https://wrapdb.mesonbuild.com/v2/pcre2_10.46-1/get_patch",
        "761d16c89b9c13812842916b7ee970650ee7c1810f83bc567351faf7365b66be"),
    "wrap/proxy-libintl-0.5.tar.gz": (
        "https://github.com/frida/proxy-libintl/archive/refs/tags/0.5.tar.gz",
        "f7a1cbd7579baaf575c66f9d99fb6295e9b0684a28b095967cfda17857595303"),
    "wrap/zlib-1.3.1.tar.gz": (
        f"{WRAPDB}/zlib_1.3.1-1/zlib-1.3.1.tar.gz",
        "9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23"),
    "wrap/zlib_1.3.1-1_patch.zip": (
        "https://wrapdb.mesonbuild.com/v2/zlib_1.3.1-1/get_patch",
        "e79b98eb24a75392009cec6f99ca5cdca9881ff20bfa174e8b8926d5c7a47095"),
    # (Debian's are too old for this QEMU)
    "include/winhvplatformdefs.h": (
        f"{MINGW}/winhvplatformdefs.h",
        "db5c73363a3028e25dad027f210a25a6cc99da39375882a6c2d2720d0e3b5384"),
    "include/winhvplatform.h": (
        f"{MINGW}/winhvplatform.h",
        "c5a626d2f6c6b067fa1080a5eb15a8e6223ae6c53351efd3fea7b0e2bcd21c5b"),
    "include/winhvemulation.h": (
        f"{MINGW}/winhvemulation.h",
        "ebcee5e64f4ab386351bbfc4312267a8bd5b6d478327ed5435aab3bdba9f9de2"),
}


def fetch(src):
    for name, (url, want) in SOURCES.items():
        path = os.path.join(src, *name.split("/"))
        if os.path.isfile(path) and sha256(path) == want:
            continue
        os.makedirs(os.path.dirname(path), exist_ok=True)
        print("fetching", url, flush=True)
        # (some of these hosts refuse Python's own name)
        req = urllib.request.Request(url, headers={"User-Agent": "curl/8"})
        for left in (2, 1, 0):
            try:
                with urllib.request.urlopen(req, timeout=60) as r, open(path + ".part", "wb") as f:
                    shutil.copyfileobj(r, f)
                break
            except OSError as e:
                if not left:
                    raise
                print(f"  {e}: once more", flush=True)
                time.sleep(5)
        got = sha256(path + ".part")
        if got != want:
            os.remove(path + ".part")
            sys.exit(f"{name}: the hash is {got}, not {want}")
        os.replace(path + ".part", path)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--sources", action="store_true", help="only fetch and check the sources")
    a = ap.parse_args()
    src, out = os.path.join(WORK, "src"), os.path.join(WORK, "out")
    fetch(src)
    if a.sources:
        return
    if shutil.which("docker") is None:
        sys.exit("Docker is needed (docker not found)")
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)
    os.makedirs(OUT, exist_ok=True)
    # Git Bash would rewrite the /container/paths in the arguments
    subprocess.run(["docker", "run", "--rm", "--platform", "linux/amd64", "-v", f"{src}:/src:ro",
                    "-v", f"{RECIPE}:/recipe:ro", "-v", f"{out}:/out", IMAGE, "sh", "/recipe/build.sh"],
                   check=True, env={**os.environ, "MSYS_NO_PATHCONV": "1"})
    # one static program: anything it needs beyond Windows' own would be missing on the user's PC
    imports = open(os.path.join(out, "imports.txt"), encoding="ascii").read().split()
    foreign = [d for d in imports if d.lower().startswith("lib") or d.lower() in ("zlib1.dll", "sdl2.dll")]
    if foreign:
        sys.exit(f"the program needs libraries that are not in the zip: {', '.join(foreign)}")

    program = os.path.join(OUT, "routedock-qemu-x64.zip")
    with zipfile.ZipFile(program, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        z.write(os.path.join(out, "qemu-system-x86_64.exe"), "qemu-system-x86_64.exe")
        for f in sorted(os.listdir(os.path.join(out, "share"))):
            z.write(os.path.join(out, "share", f), f"share/{f}")
        for f in sorted(os.listdir(os.path.join(out, "licenses"))):
            z.write(os.path.join(out, "licenses", f), f"licenses/{f}")
        z.write(os.path.join(RECIPE, "README.txt"), "README.txt")
    source = os.path.join(OUT, "routedock-qemu-source.zip")
    # (archives already: stored as they are)
    with zipfile.ZipFile(source, "w", zipfile.ZIP_STORED) as z:
        for name in SOURCES:
            z.write(os.path.join(src, *name.split("/")), f"src/{name}")
        for f in sorted(os.listdir(RECIPE)):
            z.write(os.path.join(RECIPE, f), f)
    for p in (program, source):
        print(f"{os.path.basename(p)}: {os.path.getsize(p) / 1e6:.1f} MB, {write_sha(p)}")


if __name__ == "__main__":
    main()
