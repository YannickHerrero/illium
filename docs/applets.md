# Applets

An applet is a small application living in the bar: an icon, an optional
label, and a popup opened by clicking the icon. Applets are folders under the
configuration home, `%USERPROFILE%\.config\illium\applets\<name>\`, and are
placed in the bar by name in any section of `bar.toml`:

```toml
left = ["workspaces"]
center = ["clock", "weather"]
right = ["battery", "cpu", "memory", "wifi"]
```

Built-in module names are reserved (`separator` and `drawer` among them; see
[configuration](configuration.md#bartoml)); any other name must match an applet
folder holding an `applet.toml`, or the configuration is rejected. Applets may
also be listed in the `drawer` list, folded behind a chevron until the bar is
hovered or the chevron clicked (see [drawer](configuration.md#drawer)).

Illium ships `weather`, `wifi`, `calendar`, `timezones`, `volume`, `battery`, `_template` and `_web-template`; they
are installed with the other defaults and never overwritten. `calendar` uses
`attach = "clock"`: it has no icon and opens when the date is clicked;
`timezones` uses `attach = "time"` and opens from the separate time target. Both
are loaded by the bar's `clock` entry, without changing existing calendar files;
`volume` attaches to the volume module the same way: an audio panel with the
output level and devices, the input level, a live input meter and devices, and
one slider per application playing sound. Clicking a device makes it the
default; the switch in the header mutes the output, as do `m` and the arrows
adjust the level while the popup has focus. `wifi` lists the nearby networks: `j`/`k` or
the arrows move, Enter connects (asking for the key of an unknown secured
network, stored as a WPA2 profile), `d` disconnects, `f` forgets the saved
profile and `r` rescans. The key goes to the built-in provider in memory (never logged by Illium)
and Windows stores the saved WLAN profile for the current user.
The Wi-Fi provider reads the Windows WLAN API without starting a process, chooses one interface
(the first connected one, otherwise the first available one), and reports its IP,
gateway, DNS and link speed separately from traffic. “Connected” means associated
with Wi-Fi, not verified Internet access. New secured profiles use WPA2-Personal;
use Windows Settings for WPA3-only, enterprise or specially named managed profiles.

## Anatomy

```
applets/weather/
  applet.toml    manifest
  icon.svg       monochrome bar icon, tinted with the theme's subtext color
  view.slint     popup content, prepared before desktop readiness
  weather.ps1    data provider: prints one JSON object on stdout
```

### applet.toml

| Key | Default | Meaning |
|---|---|---|
| `icon` | `icon.svg` | Bar icon, relative to the folder; `{field}` placeholders let the provider choose the file (a plain name in the folder), so a state can change the icon |
| `sprite` | none | Optional sprite-pack TOML filename; replaces the icon when valid, otherwise falls back to `icon` |
| `pulse` | none | `{field}` placeholder; while it reads `true`, the bar icon slowly fades in and out (see [animated bar icons](#animated-bar-icons)) |
| `interval` | `1m` | Provider cadence: `30s`, `10m`, `2h` |
| `label` | none | Bar text; `{field}` and `{a.b}` read the JSON |
| `timer` | none | `{field}` holding a whole number of seconds; while it does, the bar shows that duration as `H:MM:SS`, counting up every second between two provider runs, instead of `label` |
| `popup` | `{ width = 360, height = 240 }` | Popup size in logical pixels |
| `script` | `<name>.ps1` | PowerShell script run hidden with `-NoProfile -ExecutionPolicy Bypass` |
| `command` | none | Full command line instead of `script` |
| `wifi_traffic` | `false` | Merge native Wi-Fi traffic counters using the script's `connected` and `interface_guid` fields; independent of script cadence |
| `provider` | none | `builtin:clock`, `builtin:system`, `builtin:volume`, `builtin:battery` or `builtin:wifi` instead of a process |
| `focusable` | `false` | Let the popup take keyboard focus |
| `web` | none | HTML page shown in a WebView2 instead of `view.slint`, relative to the folder (see [web views](#web-views)) |
| `site` | none | `https://` URL shown in a WebView2 instead of a view; no provider runs (see [remote sites](#remote-sites)) |
| `zoom` | `1` | Zoom factor of a `web` or `site` view, 0.25 to 5; the CSS viewport is the popup size divided by it |
| `attach` | none | Built-in module (`clock`, `time`, `battery`, `cpu`, `memory`, `volume`, `window-title`) whose click opens this applet; it then has no icon and is loaded whenever that module is in a section |
| `[settings]` | empty | Passed to the provider as `ILLIUM_APPLET_<KEY>` variables |

### Animated bar icons

For a running state, such as a timer counting, `pulse = "{working}"` makes the
ordinary icon breathe: its opacity eases down and back up every 2.4 seconds
while the provider's `working` field is `true`, and it stays still otherwise
or after a provider error. The icon keeps its theme tint. It does not apply to
sprites, which animate themselves.

Set `sprite = "glitchcat.toml"` in `applet.toml`. Packs are separate data files,
so multiple packs can be installed side by side and selected by changing this
one filename (hot reload). No pet names, state names beyond the `idle` fallback,
or fixed atlas dimensions are built into Illium. A picker is not required.
For example, a pack for an 8 × 9 atlas:

```toml
sheet = "glitchcat.png"
frame_width = 192
frame_height = 208
columns = 8
rows = 9
interval_ms = 140
display_height = 28
state = "{pet_state}"
[states]
idle = { row = 0, frames = 6 }
working = { row = 7, frames = 6 }
waiting = { row = 6, frames = 6 }
success = { row = 8, frames = 6 }
error = { row = 5, frames = 8 }
```

Rows are zero-based; each animation starts at column zero. Unknown/missing
provider states use `idle`. Images retain their colors and use nearest-neighbor
sampling. The bar animates locally, independently of provider polling, and keeps
the usual label and popup click behavior. Changing rows resets the frame.
Use PNG for portable raster loading. Pack and sheet must be plain filenames in
the applet folder. Invalid/missing packs or mismatched atlas sizes log a warning
and use the ordinary icon. Frames are 1–512 pixels per dimension, the grid is
1–32 rows/columns, the atlas at most 4096 pixels per dimension, cadence
60–2000 ms, and display height 16–48 logical pixels (clamped to bar height).
Existing static applets require no changes. Older Illium builds reject the
new manifest key: upgrade Illium before installing animated applets.

### The provider

Any executable works; PowerShell needs nothing installed. It runs in the applet
folder, may take up to 20 seconds, and may print up to 64 KiB. Its first
argument, when present, is the action requested by the view. A non-zero exit
turns the bar label into `!` and the popup shows the error.

Providers run off the UI thread, one at a time per applet, on the configured
interval. Actions arriving during a run are queued in order (up to eight); periodic
refreshes do not start overlapping processes. Results from a previous configuration
load are discarded. They are ordinary commands from your configuration directory: treat
them with the same trust as `apps.toml`.

Built-in providers avoid a process for fast cadences:

- `builtin:clock`: `year`, `month`, `day`, `weekday`, `hour`, `minute`,
  `second`, `month_name`, `weekday_name`, `time`, and `weeks`, a Monday-first
  grid of `{ day, current, today }` cells.
- `builtin:system`: `cpu`, `memory_available_gb`, `memory_total_gb`,
  `memory_load`, `battery` (-1 without one), `plugged`, `processors`.
- `builtin:volume`: `volume` (percent), `muted` and `output_name` of the
  default output, `outputs` and `inputs` as `{ id, name, default }` lists of
  the active devices, `input_volume`, `input_muted`, `input_level` (peak of the
  default input at call time, in percent) and `sessions`, up to 16
  `{ id, name, volume, muted }` entries for the applications using the default
  output. It acts on the view's action:
  `set <percent>`, `up`, `down` (5% steps), `toggle-mute`, `input-set <percent>`,
  `input-toggle-mute`, `output <id>`, `input <id>` (default device for every
  role, through the same undocumented COM interface the third-party switchers
  use) and `session <percent> <id>`. Setting a level above zero also unmutes;
  `refresh` only reads. The bar reads the same endpoint for its speaker icon,
  crossed out while muted.
- `builtin:battery`: `present` (false without a battery), `percent`, `plugged`,
  `state` (`Charging`, `Full`, `Not charging`, `On battery`), `time` (to full or
  left, empty when unknown), `stats`, a `{ label, value }` list of the figures
  the battery reports (design capacity, full charge, health, cycles, power),
  `mode` (`saver`, `balanced`, `performance`, empty when unavailable),
  `saver_active`, `saver_threshold` (-1 when unavailable), `saver_forced`,
  `brightness` (-1 without an adjustable built-in display), `travel`,
  `travel_summary` (empty when travel mode can change nothing) and `error`, the
  failure of the last action. Actions: `mode <saver|balanced|performance>`,
  `brightness <percent>`, `saver <on|off>`, `travel <on|off>` and `refresh`.
- `builtin:wifi`: `connected`, `ssid`, `signal`, `rate` (receive rate in
  Mbit/s), `link_rate`, `band`, `interface_guid`, `ip`, `gateway`, `dns`,
  `status`, `networks`, a list of `{ ssid, signal, secured, known, connected,
  available }` (saved networks out of range included), and `error`, the failure
  of the last action. Actions are JSON arrays `["verb", "ssid", "key"]` with the
  verbs `refresh`, `connect`, `disconnect`, `forget` and `settings`.
  It runs on a worker thread, like `builtin:volume`.

### Battery panel

`battery` attaches to the battery module and uses only generic Windows
interfaces, so it works on any laptop; a control the machine lacks is hidden.

- Charge, state and remaining time come from `GetSystemPowerStatus`; capacities,
  cycles and power from the battery class driver (the source of
  `powercfg /batteryreport`). Batteries reporting relative capacities show no
  Wh figures, and several batteries are summed. "Not charging" while plugged in
  is how firmware charge limits appear; Illium does not set such limits,
  which are vendor specific.
- The power mode is the Windows setting of the same name (the power mode
  functions of `powrprof.dll`, undocumented but used by the Settings app). It
  applies to the current power source, and like Windows it is only offered
  while the Balanced plan is active.
- Brightness uses the WMI brightness classes of built-in displays; external
  monitors are not adjusted.
- The battery saver switch keeps it on whenever the machine runs on battery,
  by setting its threshold to 100% in the active plan; switching it off
  restores the previous threshold (20%, the Windows default, if unknown).
- Travel mode turns on Power saver mode and the battery saver and lowers the
  brightness to 40% at most, then restores the previous values when switched
  off. The values to restore are kept in `battery.json` in the configuration
  home, so they survive a daemon restart.

No setting needs administrator rights. The panel refreshes every 5 seconds
while open.

### Timezone viewer

The time popup compares Local, London, Paris and Tokyo across 24 shared hourly
columns. Accent shading marks daytime (08–18), muted cells mark night, the current
hour is highlighted and a vertical accent line indicates the current minute.
Midnight cells show the new date. All colors come from the active Illium theme.
The view refreshes on opening and every minute; Windows time zone rules handle
summer/winter time, including skipped or repeated hours.

Edit `[settings].zones` in `applets/timezones/applet.toml` to change cities:
`City|Windows time zone identifier`, separated by semicolons. For example,
`London|GMT Standard Time;Paris|Romance Standard Time;Tokyo|Tokyo Standard Time`.
Adjust the popup height if adding more rows. The new folder is installed alongside
existing applets without overwriting the calendar or bar configuration.

Provider regression checks (including DST and date rollover):
`powershell -NoProfile -ExecutionPolicy Bypass -File tests/timezones-provider.ps1`.

### Wi-Fi panel

The panel uses English labels, status messages and decimal byte units (`KB/s`,
`MB`, `GB`). SSIDs retain their original Unicode characters; diagnostics returned
by Windows itself may follow the Windows display language. Texts without a
`font-family` use Illium Mono, the shell's font, which covers Japanese; the
software renderer has no glyph fallback, so a view naming another family only
shows the characters that family has.

The 480×600 logical-pixel panel separates the connected-network header, traffic,
interface details and scrollable saved/other networks. A lock means secured, not
necessarily WPA2. Saved networks that are not visible remain listed as out of range.
The active connection has a filled background; the keyboard selection has an outline.
Mouse actions and the existing keyboard shortcuts are both available. Forgetting a
profile requires confirmation. Passwords stay bound to the chosen SSID across data
refreshes and are cleared on cancellation, submission and popup dismissal.

To update an existing installation, back up its `applets/wifi` directory and copy the
new manifest, provider, view and SVG files together **after** updating the daemon.
Default configuration installation never overwrites existing applet files.

### Wi-Fi traffic sampling

With `wifi_traffic = true`, the script remains responsible for discovery and actions.
Illium reads counters for exactly its connected interface GUID through `GetIfEntry2`
on a background thread, at most once per second with the popup open and once every
30 seconds otherwise. Ethernet/VPN interfaces are rejected. No additional PowerShell
process or network probe is needed for those samples.

Added string fields: `receiving`, `sending`, `downloaded`, `uploaded`, `traffic_period`.
Rates use elapsed monotonic time and decimal byte units; they are `—` until two recent
samples are available. Totals cover the current interface's monitoring period, not
Windows' historical usage or a persistent daily counter. Reloading applets, changing
interfaces, counter resets or unavailable counters restart that period. The counters
include all traffic on that adapter, not just Internet/application payload.

### The view

`view.slint` exports a component, `View` by preference, that inherits `Window`
with `no-frame: true`. Illium sets these properties when they exist:

- `busy`: boolean, true while an external or audio provider is running.
- `has-data`: optional boolean, true after a snapshot has been applied. Use it
  for an initial skeleton rather than presenting default values as real data.
  Cached data stays available when a later refresh fails.
- `open`: boolean, true while the popup is shown; the volume view runs a
  200 ms `Timer` on it to poll its built-in provider for the input meter.
- `provider-error`: string, the latest provider/JSON error (empty after success).
- `data`: your own `struct`; JSON keys map to fields (`month_name` also matches
  `month-name`). Keys the struct does not declare are ignored; type mismatches
  are reported in the popup.
- `popup-width`, `popup-height`: bind `width`/`height` to them.
- `bg`, `surface`, `overlay`, `fg`, `muted`, `accent`, `green`, `yellow`, `red`: theme colors.

Declaring `callback action(string)` and calling it re-runs the provider with
the argument, then updates `data`. A callback with multiple string arguments sends
one JSON array instead, preserving delimiters, quotes and Unicode without a custom
separator protocol. The Wi-Fi view uses `action(verb, ssid, key)`.

Images in the view load relative to the folder: `@image-url("sun.svg")`.
SVG and the usual raster formats are supported at run time; `colorize` tints
monochrome icons with a theme color.

Optional view callbacks let the applet clean up transient UI state:

- `completed()`: invoked after applying a provider result, including failures.
  The builtin volume provider waits until queued user actions finish before
  invoking it, so optimistic controls reconcile with the latest intent.
- `dismissed()`: invoked before hiding the popup (clear password input here).

Global Escape always closes the entire popup, including any inner dialog. The
`dismissed()` callback handles cleanup. A legacy `cancel() -> bool` callback may
remain in a view for its own controls, but no longer intercepts global Escape.

The opt-in native unit test `wifi_view_renders_and_pins_password_target` compiles and
renders the real Slint view headlessly and exercises connection, password-target
pinning, dismissal and forget confirmation without executing any network actions.
Set `ILLIUM_WIFI_TEST_DIR` to the Windows-visible applet folder and optionally
`ILLIUM_WIFI_RENDER_DIR` to an existing output folder for PPM snapshots, then run
that test with `--ignored`. It includes light/dark, 150% DPI and long-list fixtures.

### Web views

With `web = "index.html"` in `applet.toml`, the popup shows that page in a
WebView2 (the Microsoft Edge WebView2 Runtime that ships with Windows) instead
of compiling `view.slint`, which is then ignored. The provider, interval, icon,
label and popup size work as for any applet. Use it for animated or
image-heavy views: Slint views use a software renderer. The path uses letters,
digits, `-`, `_` and `.` only, has at most 16 components and ends in `.html` or
`.htm`.

The page is created hidden when the applet loads and kept while the applet does
not change, so opening the popup only shows it, and the page's JavaScript state
survives closing the popup. While hidden, `document.visibilityState` is
`hidden` and Chromium stops `requestAnimationFrame`; messages still arrive. Any
change to a file of the applet folder reloads the page, so a provider must
never write into its own folder.

`zoom = 0.6` scales the page like the browser's zoom: a 860 px wide popup then
has a 1433 px CSS viewport. Users cannot change it (zoom shortcuts and pinch
are disabled).

#### Remote sites

With `site = "https://notes.example.org/"` instead of `web`, the popup shows
that site as is: no provider runs (`script`, `command`, `interval` and
`label` placeholders are unused), nothing is injected and the theme colors are
not applied. With `style = "theme.css"` (a `.css` file of the folder), Illium
does inject one thing: the theme colors as `--illium-*` variables and
`color-scheme` on `<html>`, followed by that sheet in a `<style>` element, kept
up to date when the theme changes. `window.illium` stays absent, so the site
can neither act nor close the popup; the sheet typically remaps the site's own
CSS variables to the `--illium-*` ones. The same WebView2 setup applies, so the page is kept between
openings and the popup's focus, Escape and outside-click rules are the same.
The site must be self-contained: navigation, frames and requests to any other
host (including `http://`) are blocked, as for a local page, and so are new
windows, downloads and permission requests. The URL is `https://`, a host with
an optional port and an optional path; no user information, query or
fragment. A site that signs in through another host lists it in `hosts`, for
example `hosts = ["login.example.com", "cdn.example.com"]`:
navigation, frames and requests to those `https://` hosts are allowed too.
Each entry is a bare host with an optional port, and the key needs `site`.

Illium injects `window.illium` before the page's scripts run:

```js
const off = illium.on('data', data => render(data)); // returns an unsubscribe function
illium.action();                     // re-run the provider without an argument
illium.action('buy 2411');           // one argument
illium.action(['bar', '141,0,0']);   // several: one JSON array, like a Slint action(a, b)
illium.close();                      // close the popup, like Escape
illium.data; illium.theme; illium.opened; // latest values
```

Events: `data` (the provider's JSON, keys unchanged), `theme` (`bg`, `surface`,
`overlay`, `fg`, `muted`, `accent`, `green`, `yellow`, `red` as CSS colors, and
`dark`), `busy`, `error` (empty after a success), `open`, `dismissed` and
`completed`. `data`, `theme`, `busy` and `error` are replayed to a new
listener, so a page can subscribe at any time. The theme is also set as CSS
variables on `:root` (`--illium-bg`, `--illium-fg`, …) with a matching
`color-scheme`, and `prefers-color-scheme` follows it. An action argument is at
most 4 KiB.

The folder is served from `https://applet-<name>.illium.example/` (the name in
lower case, `_` replaced by `-`); use relative URLs. Each applet has its own
origin, so `localStorage` and IndexedDB are private to it and persist in
`%LOCALAPPDATA%\Illium\applet-webview`. Files are served without
`Content-Encoding`, so precompressed `.br`/`.gz` assets are not decoded.

The page is confined to its folder: navigation elsewhere, new windows, requests
to any other host (including WebSockets), downloads and permission requests
(camera, microphone, notifications, location, …) are refused. Developer tools,
the context menu, zoom and browser shortcuts are disabled. Escape and Illium's
global shortcuts never reach the page; with `focusable = true` the page gets
the keyboard as soon as the popup opens, otherwise only the mouse.

The page paints its own background; before its first frame the popup shows the
theme's background color. Without the WebView2 runtime, the popup shows the
error instead and the next opening retries. A crashed page reloads; if the
WebView2 browser process exits, the view is recreated on the next opening.
Each applet folder may hold up to 8192 files and folders.

## Popup behaviour

One popup at a time, anchored under the module and kept on screen. It closes
on a click anywhere else, on the module again, or with Escape. By default it does not take
keyboard focus, so global Alt chords keep working while it is open; a `focusable` popup
takes the keyboard as soon as it opens. Errors in
the manifest, provider or view appear in a plain popup under the icon and in
the daemon log.

## Explicit activation state

`plugins.toml` in the configuration home may contain `disabled = ["weather",
"calendar-agenda"]`. This suppresses both direct bar references and automatic
attachments without editing the package manifests or losing bar placement.
Missing state preserves existing discovery. Invalid state rejects configuration
reload. See the experimental [local plugin manager](plugins.md) for CLI commands,
packages and preservation rules. Disabling an applet does not stop external
services it controls.

## Writing your own

For a web page instead of a Slint view, start from `applets/_web-template`
(see [web views](#web-views)); otherwise:

1. Copy `applets/_template` to `applets/<name>` and rename `_template.ps1` to
   `<name>.ps1` (or set `script`).
2. Print the JSON you need from the script; declare the matching `Data` struct
   in `view.slint` and lay it out.
3. Add `<name>` to a section of `bar.toml`. The daemon reloads when a file
   under the configuration home or an applet folder changes; the view is
   prepared during startup and retained across unchanged reloads. New or changed
   views are compiled on their next opening; compilation errors are logged.

The first provider run happens right after loading; the bar shows the icon
alone until data arrives.
