"""Check that release builds carry no trace of the app lock's debug bypass.

    python tools/check_release_bypass.py                    # native/target/release and native/ui/target/release
    python tools/check_release_bypass.py path/to/folder     # another folder with the binaries

Debug builds can skip the app lock (ROUTEDOCK_LOCK=off), open the settings with a password from the environment
(ROUTEDOCK_DEV_UNLOCK) and use software security keys (ROUTEDOCK_MOCK_KEYS). That code sits behind
#[cfg(debug_assertions)], so a release build should not even hold the variables' names. This looks for
them in routedock, routedock-ui and routedock-ctl and fails if one is found.
"""
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
NAMES = [b"ROUTEDOCK_LOCK", b"ROUTEDOCK_DEV_UNLOCK", b"ROUTEDOCK_MOCK_KEYS"]
BINARIES = ["routedock", "routedock-ui", "routedock-ctl"]
BUILT = [os.path.join(ROOT, "native", *p, "target", "release") for p in ([], ["ui"])]


def main():
    folders = sys.argv[1:2] or BUILT
    ext = ".exe" if os.name == "nt" else ""
    found, checked = [], 0
    # (an old window left in native/target is not the one released)
    for folder, name in [(f, n) for f in folders for n in BINARIES if (f, n) != (BUILT[0], "routedock-ui")]:
        path = os.path.join(folder, name + ext)
        if not os.path.exists(path):
            continue
        checked += 1
        with open(path, "rb") as f:
            data = f.read()
        found += [f"{name}{ext}: {n.decode()}" for n in NAMES if n in data]
    if checked == 0:
        print(f"no RouteDock binaries in {', '.join(folders)}", file=sys.stderr)
        return 2
    if found:
        print("The debug bypass of the app lock is in a release build:", file=sys.stderr)
        for f in found:
            print("  " + f, file=sys.stderr)
        return 1
    print(f"{checked} binaries checked: no debug bypass")
    return 0


if __name__ == "__main__":
    sys.exit(main())
