"""Run both sing-box config builders on every settings file in a folder and compare (see fuzz_singbox.py).

    python native/tools/parity_singbox.py <dir> <dump_singbox.exe> [--lang ko]
"""
import glob
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import rust_only  # noqa: E402
from compare_config import walk  # noqa: E402


def run(cmd):
    r = subprocess.run(cmd, capture_output=True, encoding="utf-8", env=dict(os.environ, PYTHONIOENCODING="utf-8"))
    if r.returncode:
        raise RuntimeError(f"{cmd}: {r.stderr.strip()[-800:]}")
    return json.loads(r.stdout)


def main():
    folder, exe, extra = sys.argv[1], sys.argv[2], sys.argv[3:]
    lang = extra[extra.index("--lang") + 1] if "--lang" in extra else "en"
    same, diff = 0, 0
    for path in sorted(glob.glob(os.path.join(folder, "*.json"))):
        py = run([sys.executable, os.path.join(HERE, "py_dump_singbox.py"), path, "--seq", *extra])
        rust = run([exe, path, "--seq", *extra])
        for item in rust if isinstance(rust, list) else [rust]:
            rust_only.singbox(item)
        problems = []
        walk(rust_only.strip(py, lang), rust_only.strip(rust, lang), "$", problems)
        if problems:
            diff += 1
            if diff <= 4:
                print(f"--- {os.path.basename(path)}")
                print("\n".join(problems[:8]))
        else:
            same += 1
    print(f"same: {same}, different: {diff}")
    sys.exit(1 if diff else 0)


if __name__ == "__main__":
    main()
