# Make the player your own

Open **Settings** (the gear in the top bar), then choose **Appearance** in
the list of categories (Account, Appearance, Playback & Audio, Audio Studio,
Shortcuts, Integrations, History & Library, Extensions and About). Only the
chosen category is shown; Settings remembers it while the app is open. On a
narrow window the categories appear as a row under the Settings title. Changes
take effect as you choose them and are saved automatically.

The images in this guide show the earlier Slint frontend. The current desktop
app (`ytm-revamped-gpui.exe`) has the same Settings categories and options, but
a different layout: see [the GPUI overview](../gpui/README.md).

All images are synthetic renders: the music names, playlists and gradient
artwork are made up. They contain no account data.
The [screenshot gallery](screenshots/README.md) includes every scene at 1280×800
and the minimum window size, 900×600.

![Settings and Appearance at 1280×800](screenshots/appearance-1280x800.png)

## Appearance options

| Option | What it changes |
| --- | --- |
| **Theme** | Midnight is the default, with deep blue surfaces. Obsidian is a blue-slate palette; Graphite is a neutral charcoal palette. |
| **Accent** | Steel (the default), Brass, Sage, Teal, Iris or Rose colours the active navigation, playback controls and highlights. |
| **Custom colour** | Enter a six-digit hex colour such as `#7FAABD`, then press Enter or Apply. Letter case does not matter. Short hex codes and colour names are not accepted. The displayed colour may be adjusted slightly to keep text and focus outlines readable. Your saved colour is kept. |
| **Accent source** | Fixed colour uses your selected accent. From artwork derives an accent from the current track's artwork. Your selected colour remains the fallback for missing or unsuitable artwork. You can still change that fallback with the swatches or custom field. |
| **Density** | Comfortable gives rows and controls more room. Compact fits more music on screen with smaller rows, artwork and cards; it does not reduce text size. |
| **Corner radius** | Subtle, Default or Round changes the corners of panels and controls. Circular artwork and round buttons stay circular. |
| **Text size** | Choose 90%, 100%, 110% or 120%. Rows and cards gain room when needed for larger text. |
| **Motion** | System follows the Windows animation preference read at startup. Reduced makes transitions and wheel scrolling immediate. Full enables the short hover, selection, popup and wheel transitions. Theme and accent changes are immediate in every mode. |

The preview below the controls shows how your choices affect navigation, track
rows, buttons and the progress slider. It is a preview, so its controls do not
play music.

![Obsidian Home](screenshots/home-1280x800.png)
![Graphite Home](screenshots/home-graphite-1280x800.png)
![Midnight Home](screenshots/home-midnight-1280x800.png)
![Compact density](screenshots/home-compact-rail-1280x800.png)

Home, Library, Smart DJ and Stats are tabs in the top bar. To search, use the
search field at the top (Ctrl+F or Ctrl+L).

## Resetting appearance

**Use theme defaults**, near Theme, keeps the selected theme, density
and motion. It restores Steel, Fixed colour, Default corner radius and 100%
text size.

**Restore appearance defaults** resets the whole Appearance section: Midnight,
Steel, Fixed colour, Comfortable density, Default corners, 100% text
and System motion. Neither button changes audio settings, your account or pins.

## Where preferences are saved

On Windows, settings live in `config.toml` in the application's
`%APPDATA%/ytm-revamped/` folder. Appearance has its own `[appearance]` table.
The Settings controls are the easiest way to change it. If editing the file
manually, close the app first so an automatic save cannot replace your edits.

```toml
[appearance]
theme = "midnight"
accent = "steel"
accent_source = "fixed"
density = "comfortable"
radius = "default"
text_scale = 100
motion = "system"
```

| Key | Accepted values |
| --- | --- |
| `theme` | `"obsidian"`, `"graphite"`, `"midnight"` |
| `accent` | `"steel"`, `"brass"`, `"sage"`, `"teal"`, `"iris"`, `"rose"`, or `"#RRGGBB"` (saved in lowercase) |
| `accent_source` | `"fixed"`, `"artwork"` |
| `density` | `"comfortable"`, `"compact"` |
| `radius` | `"subtle"`, `"default"`, `"round"` |
| `text_scale` | Integer `90`, `100`, `110`, `120` |
| `motion` | `"system"`, `"reduced"`, `"full"` |

An older file without this table uses the defaults shown above. Missing fields
also default. Unknown keys are ignored, including the `sidebar` key written by older
versions; an invalid appearance value or type
falls back for that field without discarding valid neighbours, audio settings
or pins. Integer text sizes from 85 to 125 snap to the nearest supported size,
with ties going down. Values outside that range use 100. A syntactically broken
TOML file is different: the app moves it aside as `config.toml.bad-<timestamp>`
and uses default settings.

## Integrations

In **Settings**, choose **Integrations**. The switches take effect immediately
and are saved automatically. Media controls and the notification-area icon are
on by default; close-to-tray, Discord and Last.fm are off.

| Option | What it changes |
| --- | --- |
| **Media controls and the Windows media overlay** | Lets Windows media keys and the media overlay control playback. The overlay shows the track, artist, artwork and progress, with play, pause, next, previous and seek controls. |
| **Show an icon in the notification area** | Adds the player icon beside the Windows clock, with a menu for playback and the window. |
| **Keep playing in the notification area when the window is closed** | Closing the window hides it and keeps music playing. Available only while the notification-area icon is on. With this switch off, closing the window quits the app. |
| **Show what I'm listening to on Discord** | Shares the current track and artist on Discord, with artwork, playback times and a **Listen on YouTube Music** button. Requires your Discord Application ID (see below). |
| **Scrobble to Last.fm** | Sends now playing and records qualifying plays in your Last.fm listening history while connected. Requires your API key and shared secret, then **Connect Last.fm** (see below). |

Under Discord, **When paused** offers **Clear my status** (the default) or
**Show as paused**, which puts ⏸ next to the artist. This choice is available
while the Discord switch is on. If Discord is closed, the app shows
“Waiting for Discord to start.” Your status returns automatically within about
a minute and a half after Discord restarts.

### Notification area and closing the app

Left-click the notification-area icon to bring the window forward. Right-click
it for **Show Sillon** or **Hide Sillon**, **Mini player**, **Play** or **Pause**,
**Next**, **Previous**, and **Quit**. **Quit** stops playback, saves the playback
queue and exits, even when close-to-tray is on.

With the notification-area icon off, closing the window always quits. Turning
the icon off while the window is hidden brings the window back. Launching the
app a second time brings the running window forward, including when it is
hidden in the notification area. If another copy is still closing, the new
one waits for it to finish.

### Set up Discord and Last.fm

For Discord, create an application at
[discord.com/developers/applications](https://discord.com/developers/applications).
Name it **YouTube Music** so your status reads “Listening to YouTube Music”,
then copy its **Application ID**.

For Last.fm, create an API account at
[last.fm/api/account/create](https://www.last.fm/api/account/create) to get your
**API key** and **shared secret**.

Before editing credentials, quit the app using **Quit** in the notification-area
menu, or turn off **Keep playing in the notification area when the window is
closed** and close the window. Edit `%APPDATA%\ytm-revamped\config.toml`, then
start the app again. Hiding the window is not enough: the running app can save
over manual edits.

Add or update the tables below, replacing the fake example values with your own.
Do not add a second copy of a table that already exists. You only need the table
for the service you want to use. These placeholders are not working credentials.

```toml
[integrations.discord]
enabled = true
app_id = "fake-discord-application-id"

[integrations.lastfm]
enabled = true
api_key = "fake-lastfm-api-key"
api_secret = "fake-lastfm-shared-secret"
```

After restarting, open **Settings** and choose **Connect Last.fm**. Approve access
in your browser; the app shows “Connected as” followed by your account name when
ready. **Cancel** stops a connection attempt. **Disconnect** signs out of Last.fm.
Changing the API key requires connecting again; correcting the shared secret
for the same key keeps your connection. Quit before either edit and restart
afterwards.

The Last.fm login is encrypted for your Windows account in
`%APPDATA%\ytm-revamped\lastfm.bin`. The API secret is stored in plain text in
`config.toml`; keep that file private.

### When Last.fm records a play

A track must be longer than 30 seconds, and you must actually play half of it
or four minutes, whichever is shorter. Paused and buffering time do not count;
seeking forward does not add listening time. A track with an unknown duration
waits until its duration is known before it can count.

Plays are recorded only while Last.fm is connected. If Last.fm cannot be reached,
qualifying plays wait on disk and are sent later, including after restarting
the app. Each queued play is sent only to the account connected when it was
played. If you connect a different account, the original account's plays wait
until you reconnect the original account or they expire.

Plays wait for up to 14 days. The queue keeps at most 5000 plays and drops the
oldest beyond that limit. Plays Last.fm rejects as invalid are also dropped.
A crash just after Last.fm accepts plays may cause them to be sent again.

## Now Playing

Click the artwork or the upward chevron in the bottom player to open **Now
Playing**. It shows larger artwork, the track, artist and album, and the familiar
transport, like and queue controls. These control the same playback as the bottom
bar; volume stays in the bottom bar. Opening the view does not start or stop music.

Use the downward chevron, the bottom expand control again, or Escape to close it.
Navigation also closes it. Your page and scroll position remain underneath.
If a dialog, menu or suggestions are open, Escape dismisses that layer first.
The view needs a loaded track and closes when playback is cleared.

![Now Playing](screenshots/now-playing-1280x800.png)
![Now Playing at minimum window size](screenshots/now-playing-900x600.png)

## Keyboard controls

| Keys and focus | Action |
| --- | --- |
| Tab / Shift+Tab | Move to the next / previous enabled control, scrolling it into view if needed. |
| Enter | Activate the focused action, row or card. Playlist choices also use Enter. |
| Space in the main shortcut area | Play or pause. |
| Space on a row, card, ordinary icon button, sidebar item, category chip or suggestion query choice | Play or pause. |
| Space on a text button, Back/Forward button or queue Clear | Activate that control. |
| Space on a segment, colour swatch or menu item | Apply or activate that choice. |
| Space in a text field | Type a space; it never invokes playback. In a playlist dialog, Space does not select a playlist or play music. |
| Ctrl+F / Ctrl+L | Focus search and select its text. |
| Down / Up in search | Move through suggestions; Up before the first returns to the query without a selection. |
| Enter in search | Choose the selected suggestion, or submit the query. |
| Escape | Dismiss a dialog, menu or suggestions before closing Now Playing. A second Escape in search leaves the editor. |
| Alt+Left / Alt+Right | Go back / forward, including from Appearance choices. |
| Left / Right on segments and swatches | Move focus; Enter or Space applies the choice. |
| Apps key / Shift+F10 on a row or card | Open its context menu. |
| Up / Down in a menu | Move through enabled actions without wrapping. |
| Enter / Space in a menu | Invoke the selected action. |
| Escape / Tab in a menu | Dismiss it. |
| Arrows on a slider | Change by one step. |
| Home / End on a slider | Go to its minimum / maximum. |
| PageUp / PageDown on a slider | Change by ten steps. |

Dialogs keep Tab and Shift+Tab inside the panel and suppress playback shortcuts.
Text fields and stock audio widgets retain their normal editing and keyboard behaviour.

![Search with suggestions](screenshots/search-1280x800.png)
![Queue open at minimum window size](screenshots/queue-900x600.png)
![A track context menu](screenshots/context-menu-1280x800.png)
![Add to playlist](screenshots/add-to-playlist-900x600.png)

## Current limitations

- System motion reads the Windows preference only at startup. Restart the app
  after changing the OS setting. If the query fails, System uses full motion;
  non-Windows builds also use full motion for System.
- A saved non-default appearance can show the default palette for the first
  frame while settings load.
- Clicking outside search suggestions dismisses them and consumes that click.
  Click again to use the control underneath.
- Artwork accents can retain the previous accent while new artwork is loading,
  then use your fallback if the new artwork has no suitable colour. Large Now
  Playing artwork can briefly show the smaller thumbnail while it loads. There
  is no lyrics view.
- The images are software renders of the earlier frontend at 100% display scale.
  They do not show native Windows font rendering or high-DPI behaviour.

![Library](screenshots/library-1280x800.png)
![A synthetic playlist](screenshots/playlist-900x600.png)
![Offline with no saved content](screenshots/empty-offline-900x600.png)
