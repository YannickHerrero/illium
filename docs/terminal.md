# Native terminal (experimental)

`illium-terminal.exe` is a separate companion executable in this workspace.
Each window runs one configured command, PowerShell by default; WSL is
[one line of configuration](#wsl). There are no tabs, splits, plugins or SSH
profiles. Illium remains responsible for windows.

## Try it without replacing WezTerm

Build on Windows with `cargo build --workspace --release --locked`, or use the
packaged executable beside `illium.exe`:

```powershell
.\illium-terminal.exe              # open a new window, keep a resident
.\illium-terminal.exe --serve      # prewarm, no visible window and no shell
.\illium-terminal.exe --standalone # isolated process, exits with its window
.\illium-terminal.exe --status     # also records status in terminal.log
.\illium-terminal.exe --quit       # refuses while terminal windows are open
```

Closing a window terminates its own shell process; with WSL it does not shut
down the VM or intentionally terminate unrelated Linux sessions. Exiting the shell
leaves its final output visible until the window is closed. The resident keeps
one empty hidden window and shared graphics/font resources, not a hidden shell.
There is at most one resident per Windows user/session and 16 windows including
the spare. `--standalone` can use a separate `ILLIUM_CONFIG_HOME` for testing.

To enable the fastest path, **upgrade Illium too**, then set in `apps.toml`:

```toml
[apps]
terminal = "illium-terminal.exe"
```

Illium prewarms the bundled executable at startup or when this alias changes.
`Alt+Enter`, `illiumctl spawn terminal` and launcher entries pointing to the
bundled executable use direct IPC, without launching another process. An
absolute path to the executable beside the daemon also works. Explicit
arguments or another executable path retain normal Windows process launching.
A missing resident falls back to launching the bundled terminal. Quitting
Illium stops only an idle resident; existing terminal windows keep working.

The shipped alias and existing user configuration still use WezTerm: this is
an **opt-in candidate**, not an automatic replacement. Restore
`terminal = "wezterm.exe"` to switch back. No WezTerm configuration is changed.

## Preferences and theme

`%USERPROFILE%/.config/illium/terminal.toml`, respecting
`ILLIUM_CONFIG_HOME` in the **Windows** process environment:

```toml
font_family = "JetBrainsMono Nerd Font Mono"
font_size = 14.0 # points, 6..72
padding = 4     # logical pixels, 0..64
scrollback = 2000 # lines, 0..100000
osc52_copy = true # allow application clipboard writes, never reads
command = ["powershell.exe"] # program and arguments, new windows only
```

`command` is a program followed by its arguments (1 to 32 entries), started
directly in `%USERPROFILE%` without a shell wrapper.

### WSL

```toml
command = ["wsl.exe", "--distribution", "Debian", "--cd", "~"]
```

`TERM` and `COLORTERM` are forwarded into the distribution through `WSLENV`.

Use an installed monospace font. Missing preferences use these defaults.
Unknown keys, nonfinite sizes and oversized files (>64 KiB) are rejected.
Font, padding, history, OSC 52 policy and theme edits update existing windows; command
changes affect only new windows. Editing the file resets a window's zoom
when the configured font changes. There is no settings UI.

Colors come directly from `illium.toml` and `themes/<name>.toml`, using
`background`, `text`, `accent` (cursor), `overlay` (selection), `ansi` and
`brights`. Legacy themes without ANSI arrays fall back to Catppuccin Mocha or
Latte according to `mode`. Application truecolor and OSC palette overrides
remain application-controlled.

In the **theme**, not in terminal preferences:

```toml
background_opacity = 0.85
```

Default `0.85` (85% opacity); valid range `0.0..1.0`. The default background receives alpha;
glyphs, cursor, selection and explicit application background cells stay
opaque. `background_blur` in [`illium.toml`](configuration.md#illiumtoml)
blurs what shows through. Upgrade all Illium binaries before adding this field:
older schema readers reject it. The legacy `terminal_background_opacity` name is
still accepted. Ctrl+Alt+Shift+Y/U temporarily decrease/increase the shared
application background opacity by five points. See [themes](themes.md#adjust-opacity-live).

OS directory notifications trigger a bounded, debounced background reload.
Invalid edits preserve the last valid settings/palette. At initial startup,
missing/invalid files fall back to readable defaults. Theme loading does not
require a running Illium daemon and does not respawn the shell. Wallpaper/preview
edits and log writes do not trigger terminal reloads.

## Input

- **Ctrl+Shift+C / Ctrl+Shift+V**: copy selection / paste.
- **Shift+Insert**: paste. Maximum one input/paste item: 64 KiB UTF-8.
- **Ctrl++ / Ctrl+- / Ctrl+0**: zoom in / out / reset.
- **Shift+PageUp / Shift+PageDown**, mouse wheel: scrollback.
- Drag to select; hold **Shift** to select/scroll when an application owns mouse
  reporting. ANSI legacy and SGR mouse reporting are supported.
- **Ctrl+1..9** sends CSI-u, matching the existing Herdr workaround.
- **Alt+Enter** is left to Illium. AltGr/dead-key text goes through Windows
  text composition, not Ctrl+digit shortcut encoding.

Bracketed paste strips ESC so clipboard content cannot close its bracket and
inject escape-key sequences. OSC 52 clipboard **writes** are enabled by default,
so selections copied by Herdr and other terminal applications reach the Windows
clipboard. Clipboard and primary-selection targets both map to Windows text.
OSC 52 **reads remain disabled**: applications cannot retrieve clipboard content
through escape sequences. Explicit Ctrl+Shift+C/V remains available.

Any program producing terminal output (including a remote program over SSH) can
replace the clipboard. Set `osc52_copy = false` to disallow this; reload also
clears pending copies. Writes accept valid UTF-8 without NUL, at most 64 KiB per
copy. The queue holds eight copies; overflow drops the oldest. Invalid base64
or UTF-8 is ignored by the VT parser. Size/NUL/queue errors and Windows write
failures are reported without recording copied text. A busy Windows clipboard
is retried twice, with a five-millisecond delay. Copy processing does not depend
on rendering, including while minimized and after synchronized-update timeouts.

Herdr's “copied” message is not a Windows acknowledgement: OSC 52 does not return
a write-success response. The terminal does not
advertise full Kitty keyboard support. It handles alternate screen, 256 colors,
truecolor and synchronized updates with a timeout for missing end markers.

## Performance and limits

Rust + Alacritty's VT core + portable-pty/ConPTY + the configured
command. DirectWrite layouts are cached (4096 entries); Direct2D/Direct3D11 and
DirectComposition render the grid. Hardware rendering falls back to WARP if
hardware device creation fails. No Slint/WebView/Lua in this executable.

A themed GPU frame and native window are prepared **before** shell startup.
PTY creation, parsing, writing, resize and teardown run off the UI thread.
Output is parsed in 16 KiB chunks; input is bounded to 32 items and resize has
one latest-value slot. PTY output wakes the UI through a coalesced kernel event,
so nested Windows message loops cannot discard the wakeup and leave rendering
stalled until a keypress. Frames are scheduled on notifications, not an idle
animation loop. Hidden/minimized windows do not render. The grid is bounded
to 512 columns by 256 rows. More scrollback consumes more RAM.

Diagnostics are in `terminal.log` with one rotated backup, approximately 1 MiB
each. They contain opening times and errors, not terminal output or typed input.
`show_ms` measures the resident's show operation, **not** key-to-photon latency.

For a lost-first-key investigation, an isolated process can opt into bounded
startup tracing without restarting the resident or closing its sessions:

```powershell
$env:ILLIUM_TERMINAL_TRACE_STARTUP = '1'
.\illium-terminal.exe --standalone
Remove-Item Env:ILLIUM_TERMINAL_TRACE_STARTUP
```

This records at most eight paint attempts and twelve keyboard-message metadata
entries per window: elapsed time, message kind, modifier state, bracketed-paste
(editor-ready) mode and scheduling flags. It never records key values, typed
characters or terminal contents. Paint attempts do not prove pixels appeared.
Setting this variable on a client does not enable tracing in an existing resident.

Initial measurements on the development Windows machine, WSL already running:

| Probe | Samples | Median | p95 |
|---|---:|---:|---:|
| Existing WezTerm GUI, forced new process | 5 | 1023 ms | 1416 ms |
| Existing `wezterm.exe` Scoop alias, normal invocation | 10 | 1935 ms | 4113 ms |
| Native resident, direct IPC (same protocol as Illium) | 20 | **33 ms** | **48 ms** |

These are **window discovery** measurements, not actual presentation or shell
readiness, and were sampled at different times rather than in a randomized
benchmark. The IPC result exercises the same request path, not a simulated
physical hotkey. Native launches through a new client executable were roughly
75–140 ms once warm. First execution of newly built native binaries was about
2.5 s in the initial probes; a resident avoids paying this on every window but
does not remove cold startup. No attribution of that delay to Defender or WSL
has been established by profiling.

After 20 open/close cycles: about **68 MiB private / 67 MiB working set** for the
idle resident, and **0 CPU seconds recorded over a 5-second idle sample**. These
numbers exclude WSL/ConPTY helper processes and GPU memory. They are not a
promise of zero resource use or proof of lower end-to-end input latency.

Remaining validation/limitations:

- Sustained real Herdr/agent output, high-refresh typing latency and multi-monitor
  mixed-DPI use still need a longer interactive trial.
- Full Kitty keyboard negotiation, ligatures/complex cross-cell shaping, IME
  candidate positioning, search, URL launching and double-click word selection
  are not implemented.
- A GPU device loss currently requires closing windows and restarting the
  resident; automatic device recovery is not implemented.
- File-manager "terminal here" still starts in `%USERPROFILE%` (or wherever the
  configured command goes); the requested directory is not forwarded.

## Reproduce validation

The opt-in Windows library test `wsl_prompt_is_ready_before_any_user_input`
waits for a Debian WSL shell's line editor **without injecting a
startup command**, then verifies that both `a` and `b` reach the expected cursor
positions. It never presses Enter. This tests the Session/ConPTY path, not the
native window's keyboard translation or presentation.

```powershell
cargo test -p illium-terminal
# Windows wakeup regression: no visible window, shell or injected input.
cargo test -p illium-terminal --bin illium-terminal output_wake
# WARNING: overwrites the Windows clipboard; use a disposable desktop.
# Hidden native window, no shell or keyboard/focus injection.
cargo test -p illium-terminal --bin illium-terminal osc52_windows_clipboard_roundtrip -- --ignored
# Hidden GPU test: requires a desktop compositor, never shows/focuses a window.
cargo test -p illium-terminal --lib hidden_gpu -- --ignored --nocapture
# Requires WSL: starts one disposable Debian shell, checks actual CSI-u input roundtrip.
cargo test -p illium-terminal --lib wsl_preserves -- --ignored --nocapture

# Opens/closes visible test windows: do not interact with them during probes.
.\target\release\illium-terminal.exe --serve
cargo run -p illium-terminal --release --example measure_open -- 20
.\scripts\measure-terminal.ps1 -Executable .\target\release\illium-terminal.exe -WindowClass IlliumTerminal
.\scripts\test-terminal-desktop.ps1 -Executable .\target\release\illium-terminal.exe
```

Manual clipboard validation (replaces the clipboard): in a newly built terminal,
run `printf '\033]52;c;aGVsbG8=\007'` from WSL, then paste into Notepad: expect
`hello`. Next select text in Herdr and paste into Notepad, including accents,
emojis and multiple lines. Repeat with the terminal minimized during output.
Set `osc52_copy = false` in the disposable configuration and confirm OSC 52 no
longer changes the clipboard, while Shift+drag / Ctrl+Shift+C and Ctrl+Shift+V
still work; turn it back on and check live reload. Run these checks in a new
`--standalone` process so an older resident executable is not reused.

The desktop script uses a disposable configuration and verifies actual palette
pixels, invalid-opacity retention and unchanged HWND/shell PID through reloads.
It never writes the personal theme or types into another application.
Workspace Linux tests, Windows native tests and Windows/Linux Clippy are also
part of validation; see [testing](testing.md).

Third-party components retain their upstream licenses: [Alacritty terminal
core](https://github.com/alacritty/alacritty) (Apache-2.0) and
[portable-pty](https://github.com/wezterm/wezterm/tree/main/pty) (MIT). Reusing the
PTY library does not start WezTerm or its multiplexing services.
