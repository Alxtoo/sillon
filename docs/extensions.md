# Extensions (API version 1)

Extensions are opt-in programs. They are disabled when first discovered. Open
**Settings → Extensions → Open extensions folder**, copy a folder into
`%APPDATA%\ytm-revamped\extensions`, then select **Rescan**. The folder must contain
`extension.toml` and its entry file. No installer or marketplace is involved.

Turn on its switch, review its capabilities and select **Confirm enable**.
Cancel leaves it disabled. The enabled flag and confirmed capability set live in
the app's settings. The confirmation is revealed and **Confirm enable** receives
keyboard focus; **Esc** cancels. A rescan or restart rejects changed capability sets until
you confirm again. Disable stops the process; signing out suspends extensions.
They start only after the main window is shown and a session is ready.

## Manifest

```toml
id = "track-logger"
name = "Track logger"
version = "1.0.0"
api_version = 1
description = "Writes track changes to a rotating local text log."
node = "main.mjs"
args = []
capabilities = ["events.track"]
```

Alternatively replace `node` with `command = "bin/my-extension.exe"`. Exactly one
entry field is required. Node entries use the app's bundled Node executable.
Native commands must be `.exe` files. Arguments go directly to the executable,
without a command shell. The working directory is the extension folder.

Rules:

- ID equals the folder name, with 3–40 characters from `[a-z0-9-]`.
- Name: 1–60 printable characters. Description: at most 200. Version: 1–60
  printable characters. Version is a display string, not a compatibility check.
- `api_version` must be 1. Unknown keys and capabilities are errors.
- Manifest: UTF-8, at most 16 KiB. At most 20 directory entries are scanned.
- Entry paths must be relative, exist inside the canonical extension folder,
  and contain no `.` or `..`, absolute paths, drive prefixes or alternate streams.
  Reparse points/junctions/symlinks anywhere in the folder are rejected. Validation
  visits at most 4096 entries per extension, including its root directory.
- At most 16 arguments, each at most 200 printable characters.

Invalid entries remain visible with an explanation and cannot be enabled.

## Capabilities

| Capability | Grants |
| --- | --- |
| `events.track` | Track notifications and `now_playing.get` |
| `events.playback` | Playback state notifications |
| `events.position` | Position notifications |
| `read.queue` | `queue.get` |
| `commands.playback` | Play, pause, next, previous and seek |
| `commands.queue` | Add songs to the local queue |

There is no remote playlist mutation, arbitrary bridge call, account, credential,
database, file or network API.

## Protocol

Use JSON-RPC 2.0, one UTF-8 JSON object per newline on stdin/stdout. Stdout is
exclusively the protocol. The host continuously drains stderr without logging it,
retaining only its last 4 KiB in memory for failure diagnostics.
Batch requests are not supported. Request IDs must be integers or strings of at
most 128 bytes; requests need an ID. Parameters are objects with only documented
fields; omitted parameters mean `{}`.

The host sends:

```json
{"jsonrpc":"2.0","id":"initialize","method":"initialize","params":{"api_version":1,"app_version":"0.1.0","capabilities":["events.track"]}}
```

Reply within five seconds:

```json
{"jsonrpc":"2.0","id":"initialize","result":{"api_version":1}}
```

Only the confirmed capabilities are granted. After initialization, notifications
have no ID. Each is sent only with its corresponding capability:

```json
{"jsonrpc":"2.0","method":"track.changed","params":{"video_id":"fake_ID-001","title":"Synthetic song","artists":["Synthetic artist"],"album":null,"duration_s":180}}
{"jsonrpc":"2.0","method":"playback.state","params":{"state":"paused"}}
{"jsonrpc":"2.0","method":"playback.position","params":{"position_s":12.5,"duration_s":180.0}}
```

Track changes use `params: null` when the current track clears. Playback states are
`playing`, `paused`, `stopped`, or `buffering` (including loading).
Positions are sent at most once per second per extension. Track titles, album and
artist names are bounded to 128 printable characters; at most eight artists are
included. Artist/album IDs, artwork URLs and other internal fields are omitted.

Requests:

| Method | Parameters | Result |
| --- | --- | --- |
| `now_playing.get` | `{}` | Track object above, or `null` |
| `queue.get` | `{}` | Array of `{video_id,title,artists,current}` |
| `playback.play` | `{}` | `{}` |
| `playback.pause` | `{}` | `{}` |
| `playback.next` | `{}` | `{}` |
| `playback.previous` | `{}` | `{}` |
| `playback.seek` | `{"position_s":12.5}` | `{}` |
| `queue.add` | `{"video_ids":["fake_ID-001"],"next":true}` | `{}` |

Seek positions must be finite and nonnegative. Queue additions require 1–50 IDs,
each exactly 11 ASCII letters/digits/`_`/`-`. Metadata is resolved through the app's
existing `next` route, matching each requested ID; unavailable metadata fails the
whole addition. `next:true` maps to Play Next; false appends. Success acknowledges
acceptance by the local controller, not completion of audio output.

```json
{"jsonrpc":"2.0","id":1,"method":"playback.pause","params":{}}
{"jsonrpc":"2.0","id":1,"result":{}}
```

## Limits and failures

Both directions have a 64 KiB line limit, including the newline. Queue reads return
at most 500 items, and fewer when needed to fit the line budget. Each extension
may make 20 requests in any rolling one-second interval. Each app command has a
two-second timeout; timed-out metadata work cannot later enqueue tracks.

| Error | Meaning |
| --- | --- |
| `-32003`, `not permitted` | Missing capability |
| `-32602`, `invalid params` | Invalid or extra parameter |
| `-32601`, `method not found` | Unsupported method |
| `-32029`, `rate limited` | Request rate exceeded |
| `-32001`, `request timed out` | Two-second timeout |
| `-32000`, `command unavailable` | Session/controller/metadata unavailable |

Malformed protocol input, oversized lines, process exit, missed initialization,
three consecutive command timeouts and blocked output are failures. Restart
backoff is 1, 5, then 30 seconds, capped by the failure policy: three failures in
ten minutes disable the extension, so the third retry is suppressed in that case.
Settings shows the failure kind. Re-enable requires confirmation.
The host keeps each extension's rolling failure history and restart deadline
across Rescan and session suspension. These actions cannot shorten the backoff
or restore its failure budget. To recover, disable it and confirm re-enabling
(or confirm re-enabling after automatic disable). A changed manifest also
requires confirmation and starts a fresh budget. Confirming an already enabled,
unchanged extension does not reset it. This history lasts for the host's lifetime.

Before a ready session starts extensions, the app refreshes queue and current
track state from the controller. Reads therefore include state that predates
readiness; a session change cancels any pending refresh and clears the view.
Queued notifications carry a session generation. Suspension and readiness each
advance it, so old-session events are discarded at ingress fan-out and child
delivery, including during Rescan shutdown waits.

Each extension has a 256-event queue. A full queue discards its oldest position
event first; if none exists, an incoming position is dropped, or the oldest
non-position event is removed for a new non-position event. Drops are counted.
Event delivery is best effort; slow extensions cannot backpressure playback or
other extensions. Query current state when continuity matters.

On disable or app exit, the host sends:

```json
{"jsonrpc":"2.0","method":"shutdown","params":{}}
```

It allows up to one second to exit, then closes the Job Object and kills the process
tree. A child that cannot read its shutdown message is still terminated.

## Security model and its limits

**An extension is an ordinary program with your Windows user rights, not a
sandbox.** It can independently read files, access the network and launch
programs subject to OS permissions. Enable only code you trust. The capability
list governs the app protocol; it does not constrain OS file/network access.
Do not enable an extension that is supposed to be untrusted.

The app sends only the documented allowlisted fields. It does not pass cookies,
tokens, session data, account IDs, keys, stream URLs, paths or database handles.
Only its three standard pipe handles are inherited, using an explicit Windows
handle list. The child starts suspended, enters a Windows Job Object and then resumes. Limits:
256 MiB per process, four active processes, kill on Job close. These are resource
limits, not filesystem isolation or a CPU quota.
The bundled Node 24.4.0 sample runs within this memory limit. Node receives the
validated relative entry and an equivalent normal Windows working-directory path:
its main-module resolver fails on verbatim (`\\?\`) entry paths, including relative
entries resolved from a verbatim working directory. The host
still canonicalizes and validates paths before launch.

The inherited environment is cleared. Only `SystemRoot`, a system-directory
`PATH`, and `TEMP`/`TMP` pointing to
`%APPDATA%\ytm-revamped\extensions-data\<id>\tmp` are supplied. No console window
is created. Host logs contain only lifecycle outcome kinds; never child stdout,
stderr, request payloads, extension IDs or metadata.

Validation rejects reparse points and canonical path escapes at discovery and
immediately before launch. It is not protection against another process with the
same user rights changing files concurrently. Editing executable code in an
enabled extension remains a trust decision; capabilities are checked independently.

## Sample: track logger

Copy `examples/extensions/track-logger` into the extensions folder. It requests
only `events.track` and appends
`<ISO time><TAB><artists> — <title>` to `track-log.txt` beside its script.
Before exceeding 1 MiB, it rotates to `track-log.txt.1`, replacing the old backup.
This is the extension's own Node filesystem access, not a host file API.

## Troubleshooting

- **Failed:** select **View error** in Settings to open
  `%APPDATA%\ytm-revamped\extensions-data\<id>\last-error.txt` in Notepad.
  It contains only the last 4 KiB of that child's stderr from its most recent
  start, with no host text or protocol payload added. A new start removes the
  previous diagnostic; only a failed process run writes a new file (possibly
  empty if the child wrote nothing). Healthy shutdown does not write it.
  The file is raw child output, may contain information the extension itself
  prints, and is never copied into app logs. If the data directory is unwritable
  or the child replaces it/file, diagnostic creation can fail safely.
- **No extensions found:** check the folder layout and rescan; only the first 20
  entries are considered.
- **Invalid:** fix the reported manifest/path rule, then rescan.
- **Waiting for session:** sign in and wait for the app's session to be ready.
- **Failed: handshake_timeout:** answer `initialize` on stdout within five seconds.
- **Failed: protocol/line_limit:** remove stdout logging and check NDJSON framing.
- **Failed: spawn/pipe/handle_list/job/resume:** check the entry executable and OS policy. The host
  fails closed if it cannot establish containment.
- **Failed: working_directory:** the Node directory cannot be represented by an
  equivalent normal Windows path; move it to a regular directory and rescan.
- **Failed: request_timeout:** ensure the app is responsive; reduce queue-add
  batches if metadata resolution cannot finish within two seconds.
- **Failed: write_timeout:** continuously read stdin, even while doing other work.
- **Disabled after updates:** rescan and review the changed permissions.
- Changes to manifests are detected on rescan/start/restart. Restart validates the
  manifest again; changing it during execution never grants extra permissions.

The portable packaging script currently ships its README and notices, not a docs
directory. Obtain this guide and the sample from the source tree.
