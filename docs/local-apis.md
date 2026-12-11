# Local APIs (optional)

Two opt-in local endpoints let other programs on this PC see or steer playback.
Both are **off by default**. Turn them on in **Settings → Integrations → Local APIs**;
each switch applies at once (no restart) and is saved like any setting. When a switch is
off, nothing listens.

| Switch | Who uses it | Endpoint | Can change playback? |
|---|---|---|---|
| Stream widget server | 6K Labs **Amuse** (choose "Pear Desktop" as the YouTube Music app in its connection settings) and other tools written for Pear Desktop's Amuse plugin | `http://127.0.0.1:9863/query` (also `/api`) | No, read-only |
| Toolbelt volume control | **Toolbelt** (MD-5 volume in its flyout island) | named pipe `\\.\pipe\ytm-revamped-control-<pid>` | Volume and mute only |

Settings shows each one's state: off, listening, or why it could not start (for example
port 9863 already used by Pear Desktop or YTMDesktop running at the same time).

## 1. Stream widget server (Amuse / Pear Desktop compatible)

Re-implements, natively, the contract of Pear Desktop's `amuse` plugin
(`pear-devs/pear-desktop`, `src/plugins/amuse/backend.ts`, port 9863) with the full
6K Labs field set (pear-desktop PR #4721). No Pear code is used.

- **Bind:** `127.0.0.1:9863` only. Pear binds every interface; we deliberately don't, so
  the widget is reachable from this PC only (OBS browser sources on this PC work). Windows
  would let us bind `127.0.0.1:9863` while another app listens on a wildcard address
  (`0.0.0.0` or `::`, as Pear does) on the same port, and Amuse could then reach that app.
  So before listening, the server binds (never listens on) `0.0.0.0:9863`, an IPv6-only
  `[::]:9863` and a dual-stack `[::]:9863` (`IPV6_V6ONLY` off: Windows reports a dual-stack
  `::` listener, Node's default and so Pear's, only to another dual-stack bind), closing each
  probe at once; if any port is taken, Settings reports it in use and the server does not
  start (other errors, such as no IPv6 on the PC, are ignored).
- **Requests:** HTTP/1.x, one request per connection, `Connection: close` on every reply.
  The request head must arrive within 2 s and be at most 8 KiB, otherwise the connection is
  closed, as is one whose request line is not `<method> <path> HTTP/1.0` or
  `<method> <path> HTTP/1.1`. At most 32
  connections at once; extra ones are closed at once. The path is matched without its query
  string.
  - `GET`/`HEAD /query`, `GET`/`HEAD /api` → `200`, `application/json; charset=utf-8`, body below.
  - `GET`/`HEAD /` → `200`, `text/plain`, a one-line description.
  - `OPTIONS <any path>` → `204` (CORS / Private Network Access preflight).
  - Another path → `404`; another method → `405` with `Allow: GET, HEAD, OPTIONS` (both
    with an empty body).
  - `HEAD` replies carry the `GET` headers, including its `Content-Length`, without the body.
- **Headers on every reply:** `Access-Control-Allow-Origin: *`, `Cache-Control: no-store`,
  `X-Content-Type-Options: nosniff`, `Connection: close`, and `Content-Length` except on the
  `204` preflight (RFC 9110 forbids it there). Preflight replies add
  `Access-Control-Allow-Methods: GET, HEAD, OPTIONS`, `Access-Control-Allow-Headers: Content-Type`,
  `Access-Control-Allow-Private-Network: true`, `Access-Control-Max-Age: 600`.
- **Privacy:** the wildcard origin is what Amuse's hosted widget needs, so while the switch is
  on, any program or web page on this PC can read the current track. It can't change
  anything. Settings says this next to the switch.
- **Body** (every key always present, never `null`):

```json
{
  "player": {
    "hasSong": true,
    "isPaused": false,
    "volumePercent": 60,
    "seekbarCurrentPosition": 83,
    "seekbarCurrentPositionHuman": "1:23",
    "statePercent": 0.42,
    "likeStatus": "INDIFFERENT",
    "repeatType": "NONE"
  },
  "track": {
    "author": "Artist A, Artist B",
    "title": "Song",
    "album": "Album or empty",
    "cover": "https://… or empty",
    "duration": 198,
    "durationHuman": "3:18",
    "url": "https://music.youtube.com/watch?v=<videoId> or empty",
    "id": "<videoId> or empty",
    "isVideo": false,
    "isAdvertisement": false,
    "inLibrary": false
  }
}
```

  - `hasSong`: a current track with a non-empty title. Without one, the body is the
    *empty query*: every string `""`, every number `0`, `isPaused: true`, booleans `false`,
    `likeStatus` `"INDIFFERENT"`, `repeatType` `"NONE"`.
  - `isPaused`: true unless the status is Playing, Loading or Buffering.
  - `seekbarCurrentPosition` / `duration`: whole seconds (position floored, duration
    rounded; `0` when unknown); the `…Human` forms are `m:ss`, or `h:mm:ss` from one hour.
  - `statePercent`: position / duration as a fraction 0…1, clamped; `0` without a duration.
  - `volumePercent`: the app volume 0…100, rounded; known from startup (the saved volume
    the app applies), then each volume change.
  - `cover`: the same sized `https://` artwork URL Windows media controls get, else `""`.
  - `url` / `id`: only when the video id is 1–64 characters of `[A-Za-z0-9_-]`, else `""`.
  - `likeStatus`, `repeatType`, `isVideo`, `inLibrary` are fixed defaults for now.

## 2. Toolbelt volume control pipe (protocol v1)

The server side of Toolbelt's control-pipe spec (v0.7, written when Sillon was called "YTM Revamped";
the pipe and session names below keep that history). Toolbelt finds us
through our Windows media session id `YtmRevamped.Gpui.<pid>` and checks that the pipe's
server process is `ytm-revamped-gpui.exe` with that pid.

- **Pipe:** `\\.\pipe\ytm-revamped-control-<pid>` (`<pid>` = our process id, decimal), byte
  mode, created with a DACL granting access to the current user only (`D:P(A;;GA;;;<user SID>)`),
  `PIPE_REJECT_REMOTE_CLIENTS`, and `FILE_FLAG_FIRST_PIPE_INSTANCE` for the first instance (if
  that fails, another process holds the name: the server reports it and does not start). A new
  instance is listening before the current client is served. At most 4 clients are served at
  once. The server never impersonates a client.
- **Framing:** one request line → one reply line, UTF-8 JSON objects ending in `\n`. A request
  longer than 4 KiB, or one not complete within 1 s, closes the connection without a reply.
  The client closes the connection after the reply.
- **Requests** (parsed strictly: an object with exactly the keys below, else an error reply):
  - `{"v":1,"op":"get"}`
  - `{"v":1,"op":"set","volume":<integer>,"muted":<bool>}`, at least one of `volume` /
    `muted`. A non-integer `volume` is refused; an integer outside 0…100 is clamped.
    Integers outside the 64-bit range and `-0` are refused as not integers.
- **Replies:** `{"v":1,"volume":<0..100>,"muted":<bool>}`, or
  `{"v":1,"error":"<text, at most 200 chars>"}` for a bad request, an unknown `v`/`op`, a
  volume not known yet (for `get`, and for a `set` without `volume`; the app supplies its
  startup volume, so this is not expected in practice), a `set` before the app has connected
  the control, or a `set` whose change the app did not accept (`volume change not accepted`).
  Error texts are fixed and never repeat the request. `get` reports the player's level
  (rounded) and mute. A `set` queues `volume` and/or `muted` for the app as one change,
  which the app accepts or refuses whole (never one field without the other), and replies the
  requested values over the current state (the state after the change) at once, without
  waiting for the player to confirm them. Replies are sent at once (well under 100 ms); they
  never wait for the audio engine or the UI thread.
- **Mute** is the player's real mute (mpv's `mute`), not a volume of 0. It is never saved:
  every start is unmuted. The app's volume icon shows it (muted glyph, "Unmute", and the
  descriptions of the player-bar and Settings → Audio volume sliders say "Muted"). The app's
  Mute button and Mute shortcut use the same real mute: they toggle it and never change or
  save the volume. Moving either of the app's own volume sliders unmutes. The app decides this
  in command order, so a mute queued just before (even if the player has not reported it yet)
  is the one undone or toggled; the player re-reports its volume and mute, read from mpv at
  that moment, whenever a listener fell behind its events. A `set` with only `volume` changes the level and does
  not unmute (Toolbelt sends `"muted":false` when it wants to unmute); volume shortcuts don't
  unmute either. Turning the switch off stops the server from sending changes, closes every
  client and pipe instance (waiting at most 0.5 s for them, then logging it), and only then
  reports off, so it can be turned on again at once; the mute is left as it is. If a new pipe
  instance cannot be created while serving, the server closes the whole session the same way
  before reporting the failure; turning the switch off during that cleanup still waits for
  every client (at most another 0.5 s) before reporting off.
