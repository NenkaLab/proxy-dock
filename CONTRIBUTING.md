# Contributing to ProxyDock

ProxyDock was made for my own use and is shared as is, but fixes and improvements are welcome: a bug, a platform
not tried yet (macOS, Linux), a translation, the docs. By taking part you agree to the
[Code of Conduct](CODE_OF_CONDUCT.md).

## Before you start

- **Found a security problem?** Do not open an issue: see [SECURITY.md](SECURITY.md).
- **A bug or an idea?** Look through the [open issues](https://github.com/NenkaLab/proxy-dock/issues) first, then
  open one with a template. For a larger change, open an issue before the pull request so we can agree on the
  shape first.
- **A question about using it?** The [wiki](https://github.com/NenkaLab/proxy-dock/wiki) and the app's
  **How to use** page cover most things.

## Getting set up

ProxyDock 3 is written in Rust (`native/`); the window (`native/ui`) uses [GPUI](https://github.com/zed-industries/gpui). You need Rust (rustup
installs the version in `native/rust-toolchain.toml` on the first build) and Python 3 (for the engine download
script only).

```powershell
python tools\fetch_singbox.py     # sing-box and Hysteria for this PC, into bin\ (SHA-256 checked)
cd native
cargo build -p proxydock
cargo build --manifest-path ui\Cargo.toml     # the window
.\target\debug\proxydock.exe
```

Set `PROXYDOCK_HOME=<folder>` to keep the settings in another folder while you try things, so your own settings
are not touched. More on running, building and installers: [docs/Build.md](docs/Build.md).

## Checking your change

Run these in `native/`, and again in `native/ui` (the window, a workspace of its own); CI runs the same on Windows, Linux and macOS for every pull request:

```powershell
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The tests do not touch your real settings or registry (a temporary folder and `HKCU\Software\ProxyDockTest`).
Some engine tests start a real sing-box, so run `tools/fetch_singbox.py` first.

Then **try the change in the app**, on a real machine where it matters (TUN, firewall, system proxy, Direct line,
anything that changes the system). [TESTING.md](TESTING.md) (Korean) lists the checks done by hand before a
release, each with a way to undo it.

## Pull requests

- Keep one change per pull request, and keep it as small as it can be.
- Write it yourself or with an AI tool, either is fine, but check it before you send it: build it, run the tests and
  try it. Say in the pull request what you checked, how, and on which system.
- Commit messages say what changed in plain words, often with the area first:
  `Editor: Cancel and Save in the bottom pill dock`, `CI: ...`, `Test: ...`.
- Text people see in the app goes through the translation files in `locales/`. Add new strings to every language;
  if you cannot translate one, leave the English text and say so in the pull request.
- Update the docs (README, [FUNCTIONS.md](FUNCTIONS.md), the in-app help in `locales/help/`) when what a user sees
  or does changes.
- New dependencies need a license compatible with GPL-3.0; add it to `licenses/`.

## Translations

The app's strings are in `locales/<language>.json` and the in-app guide in `locales/help/`. Corrections from native
speakers are very welcome; a pull request that changes only these files does not need a build.

## License

ProxyDock is licensed under [GPL-3.0](LICENSE). By sending a contribution you agree that it is released under the
same license.
