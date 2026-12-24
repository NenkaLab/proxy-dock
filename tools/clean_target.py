"""Make native/target and native/ui/target small again without losing the latest builds.

    python tools/clean_target.py              # delete
    python tools/clean_target.py --dry-run    # only say what would go
    python tools/clean_target.py --days 3     # keep this workspace's builds of the last 3 days
    python tools/clean_target.py --if-over 30 # only a target bigger than 30 GB (tools/build_rust.py does this
                                              # after a release build)

What goes, in every profile folder (target/debug, target/release, target/<triple>/<profile>):

  incremental/                  rustc's incremental cache: remade by the next build (which is slower once)
  build/<crate>/<hash>/         for this workspace's own crates (routedock, routedock-core, routedock-ui): every build older
                                than --days, except the newest of each crate. They pile up, one per change of
                                options, features or toolchain, and `cargo sweep` does not see this layout

What stays: the outside crates' builds (slow to remake, they rarely change), anything built in the last --days,
dist/ and everything outside target/. Stop cargo (builds, tests, rust-analyzer) before running it: a file in use
cannot be deleted on Windows, and the script leaves it and says so.
"""
import argparse
import os
import shutil
import sys
import time
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
NATIVE = os.path.join(ROOT, "native")
TARGETS = [os.path.join(NATIVE, "target"), os.path.join(NATIVE, "ui", "target")]


def workspace_crates(native):
    """the package names of the workspaces' members"""
    with open(os.path.join(native, "Cargo.toml"), "rb") as f:
        members = tomllib.load(f).get("workspace", {}).get("members", []) + ["ui"]
    names = set()
    for m in members:
        path = os.path.join(native, m, "Cargo.toml")
        if os.path.isfile(path):
            with open(path, "rb") as f:
                name = tomllib.load(f).get("package", {}).get("name")
            if name:
                names.add(name)
    return names


def profile_dirs(target):
    """target/<profile> and target/<triple>/<profile>: the folders with a build/ or incremental/ in them"""
    def is_profile(d):
        return os.path.isdir(os.path.join(d, "build")) or os.path.isdir(os.path.join(d, "incremental"))

    out = []
    for a in sorted(os.listdir(target)):
        pa = os.path.join(target, a)
        if not os.path.isdir(pa):
            continue
        if is_profile(pa):
            out.append(pa)
            continue
        for b in sorted(os.listdir(pa)):
            pb = os.path.join(pa, b)
            if os.path.isdir(pb) and is_profile(pb):
                out.append(pb)
    return out


def size_of(path):
    total = 0
    for dirpath, _, files in os.walk(path):
        for f in files:
            try:
                total += os.lstat(os.path.join(dirpath, f)).st_size
            except OSError:
                pass
    return total


def gb(n):
    return f"{n / 1024 ** 3:.1f} GB"


def clean(target, days=1.0, dry_run=False, if_over=None):
    """Delete what the module's docstring says from `target`; with `if_over` (GB), only when it is bigger than
    that. Returns the exit code (1 = some folders were in use)."""
    target = os.path.abspath(target)
    if not os.path.isdir(target):
        print(f"no target folder: {target}")
        return 0
    if if_over is not None:
        total = size_of(target)
        if total <= if_over * 1024 ** 3:
            print(f"target is {gb(total)} (limit {if_over:g} GB): nothing to clean")
            return 0
        print(f"target is {gb(total)}, over {if_over:g} GB: cleaning")
    crates = workspace_crates(NATIVE)
    cutoff = time.time() - days * 86400

    doomed = []  # (path, why)
    for prof in profile_dirs(target):
        inc = os.path.join(prof, "incremental")
        if os.path.isdir(inc):
            doomed.append((inc, "incremental cache"))
        for crate in sorted(crates):
            d = os.path.join(prof, "build", crate)
            if not os.path.isdir(d):
                continue
            hashes = [os.path.join(d, h) for h in os.listdir(d) if os.path.isdir(os.path.join(d, h))]
            hashes.sort(key=os.path.getmtime, reverse=True)
            old = [h for h in hashes[1:] if os.path.getmtime(h) < cutoff]
            doomed += [(h, f"old build of {crate}") for h in old]

    if not doomed:
        print("nothing to delete")
        return 0

    freed = failed = 0
    summary = {}
    for path, why in doomed:
        n = size_of(path)
        key = (os.path.relpath(os.path.dirname(path) if why != "incremental cache" else path, target), why)
        cnt, sz = summary.get(key, (0, 0))
        summary[key] = (cnt + 1, sz + n)
        if dry_run:
            freed += n
            continue
        errors = []
        shutil.rmtree(path, onexc=lambda _f, p, e: errors.append(p))
        if errors:
            failed += 1
            freed += n - size_of(path)
        else:
            freed += n
    for (where, why), (cnt, sz) in sorted(summary.items(), key=lambda kv: -kv[1][1]):
        count = f" x{cnt}" if cnt > 1 else ""
        print(f"  {gb(sz):>9}  {where}{count}  ({why})")
    verb = "would free" if dry_run else "freed"
    print(f"{os.path.relpath(target, ROOT)}: {verb} {gb(freed)}")
    if if_over is not None and not dry_run:
        print(f"target is now {gb(size_of(target))}")
    if failed:
        print(f"{failed} folders were in use and kept in part: stop cargo and run it again", file=sys.stderr)
        return 1
    return 0


def main():
    ap = argparse.ArgumentParser(description="Delete old builds from native/target, keeping the latest.")
    ap.add_argument("--dry-run", action="store_true", help="only list what would be deleted")
    ap.add_argument("--days", type=float, default=1, help="keep this workspace's builds this many days old (1)")
    ap.add_argument("--if-over", type=float, default=None, metavar="GB", help="only when target is bigger than this")
    ap.add_argument("--target", help="one target folder (both)")
    args = ap.parse_args()
    return max(clean(t, args.days, args.dry_run, args.if_over) for t in ([args.target] if args.target else TARGETS))


if __name__ == "__main__":
    sys.exit(main())
