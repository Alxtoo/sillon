# Generate and refine Smart Playlists

In the GPUI frontend, open **Settings → Integrations → AI for Smart DJ and Smart Playlists**. Enter your model and base URL, then enable the shared provider. OpenRouter uses `https://openrouter.ai/api/v1`. A local OpenAI-compatible server can use a loopback URL such as `http://localhost:11434/v1`. Remote servers require HTTPS. Both assistants use the existing `[dj_prompts]` configuration and optional API key. [Provider and key setup](dj-prompts.md)

1. Open **Library → Smart playlists** and create a playlist or edit an existing one. Choose **Generate with AI** or **Refine with AI**.
2. Describe the change in up to 500 characters. Check the destination, model and optional data. **Interpret** sends the request.
3. Compare **Before** and **Proposed**. Edit the proposed name, groups, conditions, sort or limit using the ordinary controls. The local preview shows matching tracks and reports incomplete indexes and missing history. Zero matches is a valid result. After changing a rule, wait for its new preview.
4. **Cancel AI proposal** restores the draft you had before interpretation, including earlier manual edits. **Apply proposed rules** keeps the reviewed proposal in the editor. **Save** writes the local definition. You can keep editing or cancel the editor after Apply.

For example, ask for liked tracks last played more than 30 days ago, fewer than three skips, sorted least played and limited to 50. For an existing playlist, try `Keep my conditions, add an OR group for these two artists: "Alice" and "Energy". Change the limit to 100.` A name-only refinement keeps the existing rules, sort and limit. Refinement can require additional AND/OR conditions and change an explicitly requested name, sort or limit. Existing rules and order are preserved. Use the manual tree to remove or replace rules.

The editor understands likes, indexed playlist and library membership, artist, title, album, duration, plays, skips and last played. It evaluates rules against your local index. It cannot infer BPM, mood, genre or audio features. You can match those words in a name. For example, `title contains "Mood"` matches title text, and `liked songs by either "Alice" or "Energy", under 5 minutes` matches either artist and limits track duration. If a provider drops a musical term that you used as a name, or puts it in a different rule field, the editor asks for clarification and keeps your draft. Partial indexes or a short recording history can change which songs match. Manual editing and playback work with the assistant disabled.

For a last-play filter, give a window such as `not played in the last 30 days`, or ask for `never played`. The first includes tracks with no recorded plays. Use `last played more than 30 days ago` to require a recorded play. Excluding those older plays keeps both recently played and never-played tracks.

For a duration filter, give a comparison and units, such as `duration of at least 3 minutes`. For ordering, use `sort by recently played` for newest first, `sort by title` for A–Z, or `sort by duration, longest first`. If part of a requested edit is unclear, the editor keeps the draft and asks you to rephrase. A valid rule can match zero indexed tracks.

## What the provider receives

By default the request contains your prompt, the task instructions and rule schema, and the configured model and normal API parameters. Anything you type into the prompt is sent. You can independently choose either option for this editor session.

- **Indexed playlist names** sends up to 32 unambiguous names paired with temporary references such as `p1`. Only those references are available to the provider.
- **Current rules** sends the group structure, operators, eligible values, sort and limit. Playlist references appear only when the corresponding name is also shared. Private or ineligible text values appear as `null`. The playlist's own name stays local.

The editor displays the optional JSON before submission. Optional data has an 8 KiB limit and uses a separate message. Name matching excludes duplicates and skips path-like or identifier-like text. The app reads no catalog or listening events for the request. Preview results, database IDs, account details and device paths stay local. DJ's tag-sharing setting applies only to DJ. Canceling or applying closes the assistant and clears both sharing choices.

A rejected or delayed response leaves manual work available. If the index, account, settings or draft changes, review the current state and interpret again. Requests share Smart DJ's timeout, in-flight slot and rate limits.
