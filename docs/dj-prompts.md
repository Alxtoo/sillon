# Natural-language DJ prompts

The GPUI Smart Playlist editor shares the provider configuration. Its optional data and review controls are described in [Generate and refine Smart Playlists](smart-playlist-ai.md).

Smart DJ's manual controls work without an AI provider. Prompts are optional and
off by default. In Settings → DJ prompts, enter an OpenAI-compatible base URL
(including `/v1` when your server requires it), a model, and enable the feature.
The prompt box appears on Smart DJ only with a valid configuration. Local servers
may leave the API key unset. The app does not download or start a model.

For OpenRouter, use `https://openrouter.ai/api/v1` and the model ID you want
to run. For a local OpenAI-compatible server, use its loopback base URL and
the model name it serves. Manual Smart Playlist editing and playback work offline.

If your provider needs a key, edit the existing `config.toml` yourself:

```toml
[dj_prompts]
enabled = false
base_url = "http://localhost:11434/v1"
model = "your-model"
send_tag_names = false
api_key = "fake-example-key-replace-locally"
```

On Windows the file lives in `%APPDATA%\ytm-revamped\config.toml`. There is no key
input in the app. Surrounding whitespace is trimmed on load, as for the Last.fm
application secret. Normal atomic config saves preserve the key in that file
(and its temporary replacement); there is no additional key store. The key is
redacted in Debug, omitted from UI and diagnostic messages, and sent only in
the `Authorization: Bearer` header to the configured endpoint. Protect the config
file as you would other local secrets.

## What is sent

Each request goes to `<base URL>/chat/completions`. The JSON body contains only:

- the configured model;
- a fixed system instruction and the JSON schema of supported controls;
- your text, between 1 and 500 Unicode characters;
- `max_tokens: 1024` on every attempt, including the fallback;
- `response_format: {"type":"json_object"}` on the first attempt.

With **Send my playlist tag names** off, allowed name lists are empty. With it on,
your playlist tag names and unambiguous **smart playlist names** are included
only as allowed values in the schema. This switch covers both categories. The
note under the prompt box states the destination host and which names are sent.
Ordinary playlist names and IDs, track titles, artists, listening history, account
IDs, cookies, other tokens, file paths and device information are never read by
the request builder or included by the app. The prompt text is sent as entered;
do not put information in it that you do not want the provider to receive.

The provider's privacy policy applies to what you choose to send. The app keeps
prompt text and interpretations in memory, clears them on leaving Smart DJ or
changing accounts, and does not save them or log them. Only the resulting knobs
are saved when you select Apply.

## Interpretation and confirmation

Choose Interpret. The response cannot select tracks or execute actions. The app
accepts only a strict JSON object with these fields:

```json
{
  "familiar_discovery": 3,
  "artist_spacing": "high",
  "skipped": "fewer",
  "liked": "prefer",
  "prefer_tags": [],
  "pool": { "kind": "library" },
  "ramp": { "second_half_familiar_discovery": 4 }
}
```

Discovery values must be integers from 0 to 4. Artist spacing Low/Medium/High
maps to the existing 2/4/8-song spacing preferences. Skipped is
`include`/`fewer`/`exclude`, liked is `neutral`/`prefer`. Preferred tags have zero
to three unique allowed names. The pool is `library`, `tags` with one to three
allowed `tags`, or `smart_playlist` with one allowed `name`. Names are matched
exactly; duplicate smart playlist names are omitted to avoid ambiguous choices.
The smart playlist ID is resolved locally and saved under the current hashed
account in `[dj_sources]`; IDs and account hashes never go to the provider.

`ramp` is required and may be `null`. Otherwise its only field is
`second_half_familiar_discovery`. The deterministic planner uses that discovery
value for the second half of the preview of up to 20 songs (and of top-up batches),
while preserving locks, unique tracks, exclusions, and artist-spacing feasibility.
The manual Second-half discovery control can change or remove the ramp.

Unknown fields, invalid types, out-of-range values and disallowed names reject the
entire interpretation. JSON surrounded by prose is accepted by decoding the first
object; arbitrary response text is never displayed. The confirmation is generated
locally as plain text from validated fields, limited to 1,000 characters. Apply
sets and saves all controls; Cancel changes none. Account, library, configuration,
consent, text or navigation changes invalidate outstanding interpretations.
Mood, BPM, tempo and energy are not supported controls.

## Transport and errors

Remote endpoints require HTTPS. HTTP is accepted only for `localhost`,
`127.0.0.1` and `::1`. URLs with embedded credentials, queries or fragments are
rejected. No redirects are followed, even to the same host. The dedicated client
uses no cookie store and preserves the system's existing proxy policy.

The total operation deadline is 20 seconds, with a maximum 64 KiB response,
including streamed responses without a Content-Length. There is at most one
request in flight and at most ten HTTP attempts in any rolling minute per app
session. The app shares these limits across AI tasks. Cancel releases the
in-flight slot and every HTTP attempt already started still counts. A DJ submission
with a malformed API key also consumes one attempt, even though no request is sent.

Every request sends a fixed `max_tokens: 1024` allowance for the small JSON
answer. This bounds output tokens per request when honored by the provider;
it cannot guarantee provider-side cost, which also depends on reasoning models,
input tokens and provider pricing. The ten-attempt client budget includes retries.

If a provider explicitly rejects `response_format` with HTTP 400 or 422, the app
retries once without that field, keeping `max_tokens: 1024` under the same deadline
and request budget. It never retries without the token allowance.
The HTTP client's implicit retries are disabled. Other errors require Retry. HTTP 429, provider failures, connection errors,
timeouts, oversize responses and invalid interpretations have fixed inline
messages. Provider error bodies and raw network errors are never shown or logged.
Transport diagnostics are suppressed; app logs contain only the outcome kind.

No cloud or native account acceptance was performed during implementation.
Regression tests use loopback HTTP mocks and in-memory software windows.
