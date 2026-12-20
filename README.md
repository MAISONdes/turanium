# Turanium

A personal notch and dock for Windows 11.

Turanium sits at the top of your screen as a small pill with the time. Point at
it and it opens: music, search, clipboard history, notes, reminders, quick
settings and more. If you like, it also replaces the taskbar with a glass dock.

- **Light.** One native Rust program of about 5 MB. It usually takes 15 to 40 MB
  of memory and next to no processor time.
- **Private.** No account and no tracking. What it keeps stays in one folder on
  your PC.
- **Out of the way.** It hides for games and fullscreen videos, and shrinks to
  a thin line over maximised windows.

![The closed island](docs/pictures/closed.png)

## Contents

[Build and install](#build-and-install) · [The island](#the-island) · [The dock](#the-dock) ·
[File preview](#file-preview) · [Uninstall](#uninstall) ·
[What goes online](#what-goes-online) · [Your data](#your-data) ·
[Questions](#questions) · [Licence](#licence)

## Build and install

You need Windows 11 and [Rust](https://rustup.rs) with the Visual Studio C++
build tools.

To build a release and install it into `.\app` (keeping existing settings in
`app\data`):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

To test or build by hand:

```powershell
cargo test
cargo build --release
```

`target\release\turanium.exe` is the app; copied or renamed to
`Turanium-Setup.exe`, it opens the setup window and installs to
`%LOCALAPPDATA%\Programs\Turanium` (or a folder you choose). Turanium starts
automatically when you sign in; you can switch that off in **Settings,
General**.

How the code is put together is in [CLAUDE.md](CLAUDE.md).

## The island

Point at the pill to open it. Right-click Turanium's tray icon near the clock
for Settings. Every tab can be switched on or off there. Turanium speaks 12
languages: English, Deutsch, Español, Français, हिन्दी, 日本語, 한국어, Português
(Brasil), Русский, Türkçe, Tiếng Việt and 简体中文. It follows Windows, or pick one
in **Settings, General**.

| | |
|---|---|
| **Music**: whatever plays on your PC, with a seek bar, volume and, if you like, synced lyrics. The closed island can show the time beside the music.<br>![Music](docs/pictures/music.png) | **Search** (Alt+Space): apps, settings, files, links, paths (with Tab completion), sums, typed commands (volume, brightness, dark/light theme, focus/break timer, window arrangement, notes and tasks), text snippets and workspace profiles. With nothing typed, the last 10 things you opened.<br>![Search](docs/pictures/search.png) |
| **AI**: ChatGPT, Claude, Gemini and others, one click away in your browser.<br>![AI](docs/pictures/ai.png) | **Calendar**: the month, and reminders. Write "call mum 6pm", and the island tells you then.<br>![Calendar](docs/pictures/calendar.png) |
| **Notes**: write something down. It is saved by itself.<br>![Notes](docs/pictures/notes.png) | **File shelf**: drop files on the island, go to another folder or app, and drag them out again.<br>![File shelf](docs/pictures/shelf.png) |
| **Widgets**: weather, your drives, and a timer with focus/break sessions (lengths in **Settings, Tabs**, or `focus`/`break` from Search).<br>![Widgets](docs/pictures/widgets.png) | **Wallpapers**: sections such as Calm, Nature and Space, cut to your screen. "Daily" brings a new one every day.<br>![Wallpapers](docs/pictures/wallpapers.png) |
| **Tools**: screenshots, and files into other formats.<br>![Tools](docs/pictures/tools.png) | **Task Manager**: what your PC is doing, and an ✕ to end an app.<br>![Task Manager](docs/pictures/taskmgr.png) |
| **Screen time**: how long you used each app, today and in the last 7 days.<br>![Screen time](docs/pictures/screentime.png) | **Clipboard**: what you copied, to paste, pin, search or drag out.<br>![Clipboard](docs/pictures/clipboard.png) |
| **Notifications**: mirrors Windows notifications when running with a package identity.<br>![Notifications](docs/pictures/notifications.png) | **Quick Controls**: volume, brightness, Wi-Fi, Bluetooth, night light, dark mode and more.<br>![Quick Controls](docs/pictures/controls.png) |

**Todo**: tasks to tick off. Write "pay rent friday" and it gets that day; overdue ones turn red, and done ones fold away under "3 done".

**Popups**: volume, brightness, microphone, Caps Lock, Bluetooth devices and
reminders show in the island for a moment. A Wi-Fi network joined or left, and
a Bluetooth device going away, can too: both are off at first, in **Settings,
Popups**.

**Colours**: in **Settings, Appearance** there are several sets. "Wallpaper"
takes its colour from your desktop picture and changes with it.

### Keys

| Key | What it does |
|---|---|
| Alt+Space | Search. Enter opens, Ctrl+Enter shows the file's folder, Ctrl+Shift+Enter runs as administrator, Tab completes paths, Esc closes |
| Ctrl+Print Screen | Screenshot: drag over an area or click a window; Enter takes the whole screen, Esc nothing |
| Ctrl+Alt+← / → / ↑ / ↓ | Window arrangement: snap left or right, maximise/restore, or centre the active window (switch to Win+Alt or Off in Settings, Tabs) |
| Space on a file in Explorer | Preview |
| Win+1 to Win+9 | The dock's apps, while the dock is on |

Search and screenshots can have other keys, or none, in Settings. Alt+Space
normally opens a window's menu; that comes back when you pick another key.

### Search

- **Window commands**: type `window` (`pencere`) to list all actions for the previously focused window, or type one directly (`left half` / `sol yarı`, `top left` / `sol üst`, `maximize` / `büyüt`, `center` / `ortala`, `next monitor` / `diğer monitör`, `always on top` / `her zaman üstte`).
- **Text snippets**: type `;` to list saved shortcuts and built-in date/time keys (`;date`, `;time`, `;now`, `;tarih`, `;saat`, `;tarihsaat`), or `;key = text` (`\n` for newline, `\t` for tab) to save one; Enter pastes it into the previous app. Saved snippets can be listed and deleted in **Settings, Snippets**.
- **Workspace profiles**: type `profile new <name>` (`profil yeni <ad>`) to create a profile, `profile <name> + <target>` (optionally `| <layout>`, e.g. `| left half` or `| sol yarı`) to add an app, folder, file or URL, and `profile <name>` (`profil <ad>`) to launch its items together and arrange windows with a layout. Manage profiles and add items from the clipboard in **Settings, Profiles**.

### Reminders

Type what and when into the box in the Calendar tab, and press Enter. While you
type, the line above says what was understood.

| You write | You are told |
|---|---|
| call mum 6pm | today at 18:00, or on the day you picked in the calendar |
| dentist tomorrow 9:30 | tomorrow at 9:30 |
| report friday 10am | next Friday at 10:00 |
| tea in 5 min | five minutes from now |

Days with a reminder have a dot. If the island is hidden at that time, for
example behind a game, you hear the sound and see the reminder afterwards. If
the PC was off, you see it at the next start.

### Your calendars

The Calendar tab can show the events of Google Calendar, Outlook or Todoist
too, each calendar with a colour of its own. In **Settings, Calendar**, pick
where your calendar is, follow the three steps to copy its secret link, and
press **Paste link**: Turanium checks it at once and says how many events it
found. There is no sign-in, and Turanium only reads the calendar, every half
hour. Ten minutes before an event, the island says so; that can be switched
off on the same page.

### The file shelf

Hold the files over the pill until it opens, and drop them on "Keep on the
shelf". They stay where they are; the shelf only remembers them. The switch at
the top says what dragging out does:

- **Copy**: like copy and paste. The original stays, and the file stays on the
  shelf for the next place.
- **Move**: like cut and paste. The file goes to the new folder and leaves the
  shelf.

### Convert files

Open the Tools tab and choose files, or drag files onto the island and drop them
on "Convert". The new file goes next to the original, which is never changed or
overwritten.

| From | Into |
| --- | --- |
| Pictures | PNG, JPG, TIFF, BMP, or one PDF of several |
| Sound | MP3, M4A, WAV, FLAC |
| Video | MP4, a smaller MP4, or just the sound |
| PDF | Word, text, a picture of each page |
| Word, RTF, ODT, text | PDF, Word, text, RTF, pictures |
| Excel, ODS, CSV | PDF, Excel, CSV (a file for each sheet) |
| PowerPoint, ODP | PDF, PowerPoint, pictures |

Documents need Microsoft Office or LibreOffice (free) on the PC. Pictures,
sound, video and PDF pages need nothing. Everything happens on your PC. Files
with a password, and videos Windows can't play, can't be converted.

### Quick Controls

A click on a tile switches it, including Windows' dark mode beside night light.
The **›** opens a page inside the island: Wi-Fi networks, Bluetooth devices,
accessibility, projecting and casting. Scroll over the tiles for the other
pages. What your PC doesn't have, such as Wi-Fi on a desktop with a cable, is
grey and comes last.

## The dock

![The dock](docs/pictures/dock.png)

Off at first. Switch it on in **Settings, Taskbar**, and it takes the place of
Windows' taskbar:

- your pinned apps, running apps, and live previews of their windows
- tray icons, battery, microphone, and a clock if you want one
- unread notifications counted on the apps
- at the bottom, top, left or right, on one screen or all
- hanging from the edge like the island, or floating
- hidden while a window is maximised, always, or never

Drag apps to reorder them. Drop a file on an app to open it there.
Right-click the Start button for Windows' quick links menu (as Win+X), and an
app for **End task** when it is on in Windows' settings. To get Windows' own
taskbar back, right-click the dock or Turanium's tray icon. Right-clicking the
dock also gives Windows' Task Manager, Settings, Pause notch, Restart and Quit,
so the tray icon can be switched off in **Settings, General** while the dock is
on; with the dock off the icon stays, since it is then the way to Settings and
Quit. If Turanium ever stops unexpectedly, Windows' taskbar comes back by
itself.

## File preview

Select a file in Explorer or on the desktop and press **Space**. The arrow keys
go on to the next file; Space or Esc closes it.

## Uninstall

**Windows Settings, Apps, Installed apps, Turanium, Uninstall.** You can keep
your settings and history, or delete them too.

## What goes online

Only this. There is no account and no tracking, and nothing about you or your
files is sent.

| Service | When | What it gets |
|---|---|---|
| Open-Meteo | in the Widgets tab, once you typed a place | that place |
| Wallhaven, Picsum, Bing | in the Wallpapers tab, and once a day with "Daily" on | the section you look at |
| LRCLIB | while music plays, with "Synced lyrics" on (off at first) | the song's title and artist |
| Your calendar's service (Google Calendar, Outlook, Todoist) | every half hour, once you pasted its link in Settings, Calendar | a request for that calendar, by its link |
| Google | only when you pick "Search the web for …" | the words you typed |

As with any website, these services see your internet address. See
[PRIVACY.md](PRIVACY.md) for the full details.

## Your data

Everything is in the `data` folder next to `turanium.exe` (by default
`%LOCALAPPDATA%\Programs\Turanium\data`, or `.\app\data` when installed with
`scripts\install.ps1`).

| What | Where |
|---|---|
| Settings | `config.toml` |
| Clipboard history (at most 200 items; pictures at most 200 MB) | `clipboard\` |
| Screenshots, until you delete them | `screenshots\` |
| Wallpapers you picked, and a copy of your own one | `wallpapers\` |
| The last things opened from Search | `search.json` |
| Text snippets and workspace profiles | `snippets.json`, `profiles.json` |
| Notes and tasks | `notes.json`, `todos.json` |
| Reminders, until a week after their time | `reminders.json` |
| The links of the calendars you follow, always encrypted (their events are not kept) | `calendars.json` |
| Where the files on the shelf are, not the files themselves | `shelf.json` |
| How long each app was in front and in the background, for at most 14 days | `screentime.json` |

Copies from password managers are encrypted with DPAPI so only your Windows
account can read them. You can also leave them out in Settings.

**Screen time** never leaves your PC. It counts only names of apps and minutes,
not what you do in them. "Background" is how long an app ran behind another one,
also in the tray, while you were at the PC; it counts for apps you have opened in
the last days, and isn't part of the total. To stop it, switch the tab off in
**Settings, Tabs**; the bin in the tab deletes what was counted.

## Questions

**A song doesn't show up.** The app that plays it must appear in Windows' own
media controls. Browsers, Spotify and most players do.

**Notifications ask for an administrator.** Windows lets only apps with a
package identity read notifications. Turanium carries a small signed package of
its own; Windows accepts it once you trust its certificate, which takes one
administrator Yes, during installation or later from the Notifications tab.
Then Turanium restarts. The certificate's key was destroyed right after signing,
so nothing else can ever be signed with it; a new package would come with a new
certificate and one more Yes.

## Licence

MIT, see [LICENSE](LICENSE).
