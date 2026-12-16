# Privacy

**In short:** Turanium has no account, no advertising and no tracking. What the
app keeps stays in its local `data` folder on your PC.

## What the app uses on your PC

| What | What for | Kept |
|---|---|---|
| What you copy | the clipboard history | at most 200 items unless you choose another number, until you delete them |
| Your notifications, if Windows gives it access | to show them in the island | not saved |
| Which app is in front and which run behind it | screen time: names of apps and minutes | at most 14 days |
| Wi-Fi networks nearby, when you open their list | to show and join them. Windows counts this as your location and asks you first | not saved |
| What plays on your PC | the music tab | not saved |
| Notes, tasks and reminders you write | to show them and remind you | until you delete them; reminders until a week after their time |
| Text snippets and workspace profiles you create | quick expansion and launching from Search | until you delete them |
| The link of each calendar you follow | to show its events | until you remove it, always encrypted for your Windows account; the events are not saved |
| Files you put on the shelf | to drag them out again | only where they are, not the files |
| Screenshots you take, wallpapers you pick | to show and use them | until you delete them |
| The last things you opened from Search | to offer them again | the last 10 |

All of it is in the `data` folder beside `turanium.exe`, and so are your
settings, with the place you typed for the weather. Copies from password
managers are encrypted for your Windows account (DPAPI), and you can leave them
out in Settings.

## What goes online

| Service | When | What it gets |
|---|---|---|
| [Open-Meteo](https://open-meteo.com) | in the Widgets tab, once you typed a place | that place |
| [Wallhaven](https://wallhaven.cc), [Picsum](https://picsum.photos), [Bing](https://www.bing.com) | in the Wallpapers tab, and once a day with "Daily" on | the section you look at |
| [LRCLIB](https://lrclib.net) | while music plays, with "Synced lyrics" on (off at first) | the song's title and artist |
| Your calendar's service (Google Calendar, Outlook, Todoist) | every half hour, once you pasted a calendar's link in Settings | a request for that calendar, by its link |
| Google | only when you pick "Search the web for …", in your browser | the words you typed |

As with any website, these services see your internet address, and their own
privacy rules apply. Nothing is sold or given to anyone else.

## What you can do

- Switch off any tab in **Settings, Tabs**. Screen time and notifications stop
  with theirs; the clipboard history has its own switch in Settings.
- Delete single entries or everything in each tab, or delete the `data` folder.
- Uninstalling Turanium asks whether to keep or delete its settings and history.
