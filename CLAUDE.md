# Turanium: notes for coding agents

A Dynamic-Island-style notch and a taskbar replacement ("the dock") for
Windows 11. One Rust program of about 5 MB, no framework, no web view. The
[README](README.md) says what it does for people; this file says how it works
and what to watch out for. Keep it true: when you change something described
here, change it here too.

## Origin

Based on PixelPerch 1.2.10 (MIT). The upstream name does not appear in the app
or README; `LICENSE` is preserved as-is, and `legacy/flux-slint` archives the
earlier Rust + Slint version (not built).

## Local build notes and extras

- **Names**: the exe is `turanium.exe`, installed by default to
  `%LOCALAPPDATA%\Programs\Turanium`; window classes (`Turanium*`), the Run
  value (`Turanium`), the Uninstall key (`...\Uninstall\Turanium`), the
  single-instance mutex (`Local\Turanium.SingleInstance`) and the clipboard
  marker (`TuraniumInternal`) all use Turanium.
- **Updates disabled**: `update::ENABLED` is false and `FEED` defaults to
  `None` (overridable at build time via `TURANIUM_FEED`). The update switch and
  button are hidden; the update code still builds and its tests still run.
- **A package identity of its own**: `package\turanium.msix` (`Turanium.Personal`,
  publisher `CN=Turanium Dev`) and `package\turanium.cer` are embedded and
  `setup::identity::ENABLED` is true. Its certificate's key was destroyed
  right after signing; see "Setup, identity, updates".
- **Search extras** (`src/search/`): direct URL opening (`url.rs`), typed
  local/UNC path opening and `Tab` completion (`pathopen.rs`), `Ctrl+Shift+Enter`
  elevation via `ShellExecuteExW` `runas` with `wt.exe` fallback for Windows
  Terminal (`shell.rs`), bilingual (English/Turkish) typed commands for volume,
  brightness, Windows theme, notes and tasks (`commands.rs`), `;`-prefixed text
  snippets with built-in dynamic date/time keys (`snippets.rs`, `data\snippets.json`,
  Settings page `settings/snippets.rs`), and workspace profiles that launch groups
  of apps, files, folders and URLs sequentially (`profiles.rs`, `data\profiles.json`,
  Settings page `settings/profiles.rs`). Directory listings, UAC launches,
  COM/WMI/registry work, profile launches and note/task/snippet/profile writes run
  off the UI thread and answer through `AppEvent::Search`.
- **Focus/break timer & theme tile**: the Widgets timer (`src/widgets/timer.rs`,
  `panel.rs`) adds a focus/break cycle (`[widgets] focus_minutes` and
  `break_minutes`, 1–180, with `Settings, Tabs` sliders and bilingual Search
  commands `odak`/`pomodoro`/`focus`/`mola`/`break` routed via
  `AppEvent::StartTimer`) where finishing focus starts a break automatically and
  finishing a break offers a button to start focus again; Quick Controls
  (`src/controls/theme.rs`, `service.rs`, `panel.rs`) adds a Dark mode switch
  tile beside Night light, sharing the Personalize registry helper with Search.
- **Window management** (`src/window/arrange.rs`, `[windows] keys`): global
  `Ctrl+Alt+arrows` (`Win+Alt+arrows` or `off`, in `Settings, Tabs`) snap left/right,
  maximise/restore and centre the foreground window with DWM invisible-border
  compensation and PerMonitorV2 physical coordinates respecting `rcWork`; Search
  adds bilingual window commands targeting the pre-open foreground window
  (`AppEvent::CloseAndArrange`), and workspace profiles accept per-item layouts
  (`| <layout>`, `ProfileItem.layout`) applied off the UI thread after launch.
- `core.autocrlf` is off in this repository, so files keep CRLF or LF as they
  came. Check `git diff --ignore-cr-at-eol` when a diff looks too big.

## Commands

```powershell
cargo test --quiet                                              # all tests; about a second
cargo test --quiet --features store                             # store-feature build tests
cargo build --release                                           # 1 to 4 minutes (LTO)
powershell -ExecutionPolicy Bypass -File scripts\install.ps1    # build, then install to .\app and start
```

- Rust 2024, `windows` crate 0.101, MSVC toolchain. `.cargo/config.toml` links
  the C runtime statically, so no redistributable is needed.
- `#[ignore]`d tests touch the real PC (they read windows, start Office or
  LibreOffice, play with the tray). Read one before running it. Those called
  `picture_...` only draw pictures and are safe.
- On the owner's PC, Rust is in `E:\Rust` and everything the build writes
  belongs on `E:`, never on `C:`. `install.ps1` sets this up. For cargo by hand,
  set: `RUSTUP_HOME=E:\Rust\rustup`, `CARGO_HOME=E:\Rust\cargo`, `TEMP` and
  `TMP` = `<repo>\.tmp`, and put `E:\Rust\cargo\bin` on `PATH`.
- `app\`, `.tmp\`, `dist\` and `target\` are not in git. `app\` is the owner's
  own installed copy, **with their settings and history in `app\data`**.

## How it is put together

**One UI thread, one `App`** (`src/app.rs`). It owns the config, graphics,
panels and tray icon, and reacts to window messages. Everything slow runs on a
thread from `net::spawn` (COM ready, multithreaded) and answers with an
`AppEvent` through `EventSender` (`src/events.rs`). Never block the UI thread.

**Drawing.** The glass, sizes and springs are Windows.UI.Composition visuals
(`src/render/island.rs`), animated by Windows itself: the app does no work per
frame. Content is drawn with Direct2D and DirectWrite through `Painter`
(`src/ui/painter.rs`), in DIPs, only when something changed. While drawing,
panels push `HitRegion`s; clicks are matched against those.

**Panels.** Each tab implements `Panel` (`src/panels/mod.rs`): `draw`,
`on_open`, `on_close`, `on_action`, `on_event`, and more with defaults
(`on_press` and `on_press_move` for selecting text, `on_hover` for what the
wheel is over, `holds_open` while it has the keyboard). A tab costs nothing
while closed: what it needs starts in `on_open` and stops in `on_close`. Two
work from the start: reminders are waited for (only while there are any), and
screen time is counted. Both end when their tab is switched off (`Drop`).

To add a tab: a variant in `PanelId` (names, title, glyph), a line in
`make_panel` (`app.rs`), its `Action` variant (`ui/hit.rs`), its place in
`PANELS` (`config/mod.rs`), a `picture_` test, and the README. People who have a
`panels` list of their own don't get a new tab from `PANELS`: add it to
`LATER_PANELS` and raise `PANELS_VERSION`, and it is added to their list once.
Settings lists every tab by itself.

What a tab keeps goes through `kept.rs`: a JSON file written whole or not at
all, and put aside as `.bad` when it can't be read. Text is typed into a
`Field` (one line) or a `TextBox` (several, with selection and undo).

**Config.** `data\config.toml` next to the exe. Every key is optional, unknown
keys are reported, and edits take effect at once (`config/watch.rs`). The
Settings window only changes single keys in the text (`settings/edit.rs`), so
comments and order stay.

| Folder | What is in it |
|---|---|
| `app.rs`, `layout.rs`, `presence.rs`, `monitors.rs` | the island: sizes, when it hides, goes slim or opens, which screen |
| `window/` | the overlay window, tray icon, hotkeys, keyboard hooks, window arrangement, watching other windows |
| `render/`, `ui/` | compositor visuals, devices, pictures; painter, tabs, text field, logos |
| `music/`, `search/`, `ai/`, `calendar/` (with reminders), `todo/`, `notes/`, `widgets/`, `wallpaper/`, `tools/`, `shelf/`, `taskmgr/`, `screentime/`, `clipboard/`, `notifications/`, `controls/` | one per tab |
| `popups/` | volume, brightness, Caps Lock and so on, and keeping Windows' own popups away |
| `preview/` | Space on a file in Explorer |
| `taskbar/` | the dock |
| `settings/` | the Settings window |
| `setup/`, `update/` | installing, package identity, removing; updates |
| `kept.rs`, `net.rs`, `log.rs`, `support.rs`, `autostart.rs` | small files in `data\`, web requests, debug output (never to disk), "this PC doesn't have that", starting with Windows |

Every file starts with a `//!` comment saying what it is for. Read that first.

## The dock

`src/taskbar/`. A thread-local `Host` on the UI thread owns a `Bar` per screen.

- **Speed** (`[taskbar] speed`): `IslandVisual::set_pace` scales its springs
  and fades; the bars get it from the config, popups from the thread-local
  `taskbar::pace()`, the zoom from `Lens::step(pace)`.
- **Hiding Windows' taskbar** (`explorer.rs`): it is set to auto-hide and its
  windows are hidden. What it was before goes into `data\taskbar-hidden.txt`
  *first*, so every way out can restore it: quitting, the next start, and the
  watchdog (`--watchdog <pid>`, a second copy of the exe that waits for the
  first to end). Never change this order. Explorer shows its bar again whenever
  it likes, so a hook (`Keeper`) hides it at once; it must end before `restore`.
- **Calling a tucked dock** (`tuck.rs`, `hide.rs`): its window is then a strip of
  2 px, at the bottom along the whole edge. The time runs from the first touch,
  never from the last move.
- **Space for maximised windows** (`workarea.rs`): set without announcing it.
  Explorer puts its own value back whenever it hears of a change, and the two
  would argue for ever.
- **Right-clicking the dock** (`buttons.rs`, `dock_lines`) also offers
  Settings, Pause notch, Restart and Quit, so the tray icon can be hidden
  (`general.show_tray_icon`, on by default; its menu stays while shown). It
  is visible whenever the dock is off, whatever the switch says: then it is
  the only way to Settings and Quit.
- **Tray icons** (`tray/`): our own `Shell_TrayWnd` window gets them first and
  passes everything on to Windows' taskbar. Icons of programs run as
  administrator never reach us, nor do those added while Windows' taskbar is in
  front of ours (at sign-in, when everything starts at once); `held.rs` adopts
  them. An adopted icon doesn't say where its clicks go, so until its app has
  answered `ask_silent` it is "silent": a click opens its program instead.
- **Apps that leave the taskbar and come back** (`tray/host.rs`): an app that
  goes to the tray calls `ITaskbarList::DeleteTab`, and later `AddTab`. Windows
  finds the taskbar for that through the `TaskbandHWND` property of the first
  `Shell_TrayWnd`, which is ours. Without Explorer's own value on it, `AddTab`
  fails, the window keeps its `ITaskList_Deleted` mark, and the app is missing
  from the dock until it is restarted. `AddTab` sends no message either, so the
  dock looks again half a second after a window has changed.
- **Re-entrancy**: menus and COM calls pump messages while `Host` is borrowed.
  Messages that come then are queued (`Deferred`). Keep to that pattern, or it
  panics, and a panic ends the app (`panic = "abort"`).
- **Pins** are imported from Windows once, then kept in the config.
- `[taskbar] preview = true` draws the dock over Windows' taskbar without
  hiding it. Use that to look at changes.
- **Icons on hover**: some apps ship another drawing for large sizes
  (DBeaver). The zoom takes the largest size with the dock icon's outline,
  else that icon made larger (`icons::zoom_pixels`); `audit_icon_sizes_match`
  checks every pin and window.

The island and dock must survive "minimise all" and "show desktop": while that
happens, the desktop briefly looks like a fullscreen window, so both look again
once the windows have settled (`window/foreground.rs`, `TIMER_SETTLE` in
`app.rs`, `taskbar/tuck.rs`).

## Setup, identity, updates

There is **one exe with several jobs** (`src/setup/mod.rs`):

| Started as | Does |
|---|---|
| a name containing "setup", no arguments | the install window |
| `--install-to <dir>` | installs silently, without setting up notifications |
| `--update <dir>` | takes the place of the app in `<dir>` and starts it |
| `--uninstall` | copies itself to the temp folder and continues there as `--uninstall-from <dir>` |
| `--trust`, `--untrust` | as administrator: the certificate, nothing else |
| `--settings`, `--watchdog <pid>` | opens Settings; see "The dock" |
| anything else | the app |

Installing is per user: no administrator, an entry in `HKCU\...\Uninstall\Turanium`,
a Start menu shortcut (`Turanium.lnk`), and the Run entry (`Turanium`) the app
itself writes at its start.

**Package identity** (`setup/identity.rs`). Reading notifications needs one. A
small signed sparse package (`package\turanium.msix`, made from `package\content`
by `scripts\make-package.ps1`) with an "external location" gives it to the exe
in its folder. Its name, publisher and version (`Turanium.Personal`,
`CN=Turanium Dev`, 1.0.0.0) stand in `AppxManifest.xml`, in `identity.rs` and,
for name and publisher, in `res\app.manifest`; a test checks they agree.

- Windows takes the package only once its certificate (`package\turanium.cer`)
  is trusted on the PC (`TrustedPeople` of the machine). That is the one
  administrator Yes: asked when the install window's notifications switch is
  on, or later from the Notifications tab (`--trust` as administrator). After
  that Turanium registers the package for its folder and restarts.
- The certificate is self-signed and its key was made non-exportable and
  destroyed right after signing, so trusting it can't be abused. A new package
  therefore means a new certificate, and one more administrator Yes for every
  PC. Avoid changing `package\content`; if you must, raise the version there
  and in `identity.rs`, then run `make-package.ps1`.

- Windows ends every process of a package when the package is removed. So the
  setup must not belong to it: as built, the manifest names a package that
  doesn't exist (`Turanium.SetupApp`), and installing writes the same bytes
  with `Turanium.Personal`. Both suffixes (`SetupApp` and `Personal`) have the
  same length (8 bytes) on purpose.
- The setup runs in the downloads folder and can ask for an administrator, so it
  loads DLLs only from System32 (`build.rs`, `setup::run`). Keep that.

**Updates** (`src/update/`). Disabled in this copy (`update::ENABLED = false`,
`FEED = None`). When enabled and built with `TURANIUM_FEED` set to a base URL
such as `http://127.0.0.1:8765/`, it reads `update.json` and verifies an ECDSA
P-256 signature over `Turanium update\n<version>\n<size>\n<sha256>` against
`res\update-key.txt`.

## Making a release

Not used in this copy: `scripts\release.ps1`, `sign-update.ps1` and
`make-keys.ps1` are unused upstream scripts. `make-package.ps1` is used: it made
Turanium's own package (see above).

## The Microsoft Store's copy

Not used in this copy: `--features store` (`src/store.rs`) is kept compiling and
tested, while `scripts\store.ps1` and Store publishing are unused.

## Decisions already made

- **Light above all.** No background polling beyond the cursor check of the
  closed island and, while screen time is on, one look every five seconds at
  which window is in front, with one in six also at what runs; no web view, few
  dependencies. `scripts\measure.ps1` measures; results go into
  `docs\footprint.md`.
- **All data next to the exe**, in `data\`, with limits on its size. Private
  clipboard text is sealed with DPAPI.
- **Nothing goes online unasked.** New services need a row in the README's
  "What goes online".
- **The shelf never copies, moves or deletes files itself.** It keeps paths. What
  it is given is never taken as a move; dragged out, the target copies, or
  moves when the user has chosen that.
- **Screen time** knows apps by name and minutes only: no titles, no addresses.
  Background time counts only apps that were in front in the kept days (most of
  what runs is no app), never Windows' own, and only while someone is there.
- **Files are never overwritten** by the converter, and originals only read.
  Office is used in its own hidden process with macros off; an Office the user
  works in is left alone.
- **It has to work on every PC**: other drives, screens, scales, languages, no
  battery, no microphone, no Office. Missing things are greyed out or left out
  (`support.rs`).
- **New popups start off** (Wi-Fi, a Bluetooth device going away): sleep and
  wake would otherwise show them every time.
- Upstream GitHub issues and PR policies are not used in this copy; feature
  decisions belong to the owner.

## Style

- Comments and texts are short, plain English that says *why*. Test names are
  sentences about behaviour (`a_running_program_can_be_replaced`).
- Work out positions and decisions in pure functions and test those; keep the
  Win32 part thin.
- Errors are handled or logged with `log::debug`; user-facing ones are one
  short sentence without codes.
- Commits: `feat:`, `fix:`, `docs:`, `test:`, `chore:`, `refactor:`, `build:`.
- Some files have CRLF line endings, some LF. Keep what the file has.

## Looking at the result

`painter::shot` draws without a window. `shot::take` and `shot::clear` write
raw BGRA pictures into the folder named in `NP_SHOTS`; `shot::tab` draws a whole
tab, `shot::landscape` and `shot::app_icon` stand in for real pictures. This is
the safest way to check a change. Never put real content of anybody's PC into
pictures, tests or logs.

Draw a changed tab at the usual width and at the narrowest one (`NP_WIDTH=520`,
`layout::OPEN_WIDTH_MIN`), and with long values. A hanging island's contents are
narrower than `expanded_w`: its shoulders take 12 on each side.

When trying things in the running app on somebody's PC:

- Check first that no fullscreen game or call is going on.
- Put back the pointer, the clipboard and `config.toml`. Don't print the
  clipboard, window titles or network names.
- Don't switch the microphone, Wi-Fi, Bluetooth or display mode. Don't close or
  move windows that aren't ours.
- Don't turn the dock on or off for the user, and ask before restarting
  Explorer.

## Pitfalls that cost time before

- Setting a composition property plainly is ignored while a spring still runs on
  it (nearly a second), even after `StopAnimation`. Put things in place with
  `at_once2`/`at_once3` (`render/island.rs`), and set the plain value too: a
  spring started right after starts from the plain value, not the key frame.
  The ignored `live_highlight_*` and `live_shape_*` tests there show a small
  window and read its pixels.
- Bash heredocs here drop a backslash before `,`, `;` and `u` in some scripts:
  write code with backslashes through the editor, not `cat <<EOF` or `python -c`.
- A popup pushed while the island is open, hidden or paused is dropped. One that
  must be seen says so in `PopupKind::can_wait` and is shown afterwards.
- A character outside the basic plane (an emoji) comes as two `WM_CHAR`s;
  `app.rs` joins them.
- Explorer moves dragged files itself and then reports that nothing was done. It
  moves to another drive only when the preferred drop effect says so
  (`clipboard/dragout.rs`).
- Names in a program's version resource may come with a wrong length; they end at
  the first zero (`first_string` in `taskmgr/sys.rs`).
- `WM_CLOSE` to the app's windows is not "quit". `WM_APP_QUIT` is.
- A running exe can be renamed but not deleted. Updating relies on that;
  `turanium.old` is removed at the next start.
- The text painter centres vertically in its rectangle. Give text only the
  height of the lines it needs.
- Text on a composition surface must sit at whole pixels, or it shakes from one
  redraw to the next (`place` in `painter.rs`).
- Windows' "Transparency effects" may be off. Then there is no blur, and a
  denser tint is used (`render::glass_tint`).
- `SHGetFileInfo`-style icon bitmaps may have plain instead of premultiplied
  alpha; `render/image.rs` fixes that.
- In PowerShell 5.1, `$null` for a string parameter of a P/Invoke becomes "".
  Use `[NullString]::Value`.
- `Remove-Item -DeleteKey` works only with a literal `Cert:\` path, not through
  the pipeline.
- **Windows answers late in Quick Controls.** It says yes to a radio before it
  has switched it, needs seconds for the Bluetooth list right after, and lets the
  first Wi-Fi list wait until the user answered its question about location. So
  lists are read on threads of their own, a switch is waited for (`until`), and
  the panel skips states from before its last click (`is_old`).

## Calendars by link

`calendar/ics.rs` reads iCalendar files (repeats by the `rrule` crate; zones by
chrono-tz, Outlook's Windows names through Windows' ICU); `calendar/feeds.rs`
keeps the links sealed with DPAPI in `data\calendars.json`, fetches every 30
minutes on its own thread and holds the events in memory only. The secret link
is never logged or shown. Settings' page is `settings/calendars.rs`.

## Where it stands

Upstream release tracking, GitHub issues and wiki are not used in this copy.

## Not proven yet

- Two screens with different scales have only been tested as logic.
- Converting while the user's own Office is open, and icons of administrator
  programs that identify themselves only by GUID.
- Windows on ARM: the x64 build should run emulated; nobody has tried.
