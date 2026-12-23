# Accessibility

ProxyDock should be usable by everyone who needs it, including people who use a keyboard only, a screen reader,
a magnifier, large text or high contrast. It is maintained by one person, so this is a commitment to keep improving,
not a claim that every barrier is gone. This page says what works today, what is known not to, and how to tell us
about a barrier.

## Supported environments

| System | Status |
| --- | --- |
| Windows 10 / 11 | The main, tried system |
| macOS (Apple Silicon) | Built and tested automatically, not tried on real machines yet |
| Linux (x64) | Built and tested automatically, not tried on real machines yet |

The window is built with [GPUI](https://github.com/zed-industries/gpui), whose accessibility support exposes the
controls to the system's accessibility interface: UI Automation on Windows, NSAccessibility on macOS and AT-SPI on
Linux.

## What works today

**Keyboard**

- Tab / Shift+Tab move through every button, switch, combo box, input, card and list row; the focus ring shows only
  when you use the keyboard. Arrow keys that a control does not use move like Tab.
- Space / Enter press the focused control; ↑ / ↓ change a combo box or number field; Esc closes dialogs and toasts.
- Alt+1 to 9 (or Ctrl+1 to 9, Cmd on macOS) open the pages; Ctrl+F searches, Ctrl+S saves or applies.
- On the canvas, the arrow keys move along the links to the previous / next block or to the block above / below; F2
  renames, Ctrl+D duplicates, Delete removes, Ctrl+Z / Ctrl+Y undo and redo.
- Global hotkeys (set in Settings) turn ProxyDock on or off, flip an IF switch or move a group to its next member
  without opening the window.
- `proxydock-ctl` controls cards from the command line, and the web dashboard from a phone or another browser.

**Screen readers**

- Controls have a role and a name; the page rail's buttons include their shortcut, and icon-only buttons have a
  tooltip.
- Password and key fields have a show / hide button.

**Seeing the screen**

- Light, dark or system theme, and a theme colour of your choice (including the system accent colour).
- App scale, text size and a separate log text size.
- Success and warning colours have a contrast of at least 4.5:1 in both the light and the dark theme.
- The window's see-through effect can be set to none, or made to turn opaque under the mouse.
- 8 languages for all text in the app, the in-app guide and the README.

## Known limitations

- **Not tested with screen readers yet.** The roles and names are there, but NVDA, JAWS, Narrator, VoiceOver and
  Orca have not been tried systematically; expect gaps.
- **The canvas is visual first.** Blocks and their links can be reached with the arrow keys, but a screen reader
  does not yet describe how blocks are linked. The **Proxies** page lists the cards as a plain list, each with a
  summary such as `SOCKS5 127.0.0.1:1080 → Direct`.
- **Drag and drop**: linking blocks on the canvas is done by dragging; there is no keyboard-only way to draw a
  new link yet.
- **Windows high contrast mode** is not followed: the app draws its own colours from its theme.
- **Reduced motion** is not followed: dialogs fade and grow in, and some controls animate.
- The tray's status window (left click on the icon) has not been checked with a screen reader; the tray menu (right
  click) has the same main switches.

## Reporting a barrier

Open an issue with the
[Accessibility barrier](https://github.com/NenkaLab/proxy-dock/issues/new?template=accessibility.yml) form. Say what
you were trying to do, what got in the way, and the assistive technology you use; you do not need to know the cause.
Barriers are labelled `accessibility` and are treated like bugs.

If you cannot use the issue form, a regular issue or a comment on any issue is fine too.
