# Audio Studio

Settings → Audio contains a fixed ten-band equalizer, off by default. The bands
are 31, 62, 125, 250, 500 Hz and 1, 2, 4, 8, 16 kHz (−12 to +12 dB); preamp is
−12 to +6 dB. Both use 0.5 dB steps. Arrows adjust by 0.5 dB and Page Up/Down by
3 dB. Focus reveals the controls in the Settings scroll area.

Choose Flat, Bass boost, Treble boost, Vocal, Acoustic, Electronic or Late night.
Built-in presets cannot be renamed or deleted. Enter a name and choose **Save
as…** to create a user preset; **Rename** and the two-step **Delete** act on the
selected user preset. Names are trimmed, 1–40 Unicode characters, case-insensitively
unique, with at most 20 user presets. Editing bands or preamp displays **Custom
(modified)**. **Reset to Flat** clears preamp and band gains. The enable switch
bypasses processing without losing values and supports A/B comparison.

Presets store preamp and bands. Enable and Prevent clipping are independent
preferences, retained when switching presets. Per-output-device presets are out
of scope; the same settings follow output-device changes.

## Filter contract

The player owns one pure `audio_filter_chain` builder for a global Studio `af`:

1. Preamp, then a separate headroom gain stage when required.
2. Nonzero bands, in ascending frequency order.
3. Safety limiter, when clipping protection is on and possible boost is positive.

Track normalization uses mpv's per-file `volume-gain` option, with the same
attenuate-only dB calculation as before. It is independent of Studio, and never
appears in `af`. Disabling Studio leaves the global `af` empty. Per-file options
are start/user-agent/referrer plus, when needed, a UTF-8 byte-count-quoted gain,
for example `volume-gain=%5%-4.50`; there is no per-file `af`. Numbers use two
decimal places and Rust's locale-independent formatting. Normalization settings
apply to newly submitted loads/prefetches; an already queued entry retains its
own option, as with the original per-file normalization behavior.

The player requests `audio-format=float` globally. In float output, mixer gain
combines with the user's volume without the integer mixer's coarse quantization.
It follows the Studio limiter; because normalization only attenuates, it cannot
undo the limiter's ceiling. This is effective-level equivalence for Studio off,
not byte equality with the old lavfi graph.

**Known limitation:** a device or driver that forces integer output quantizes the
combined mixer gain (`round(256 * gain)`), which can reduce precision or silence
very quiet playback. Once the output format becomes available after each file
load, the player records only `audio_output_not_float` if it is not float, once
for that load, with no paths or native log text. Playback continues with the same
normalization path. There is no alternate integer-output normalization graph.

Each band uses a peaking `equalizer` with `t=o:w=1`: one-octave width matches the
approximately octave-spaced bands. Prevent clipping defaults on. The estimated
boost is `max(0, max(bands) + preamp)`; headroom is its negative. For normalization
−4.5 dB, preamp +2 dB and only the 125 Hz band at +3.5 dB:

```text
lavfi=[volume=2.00dB,volume=-5.50dB,equalizer=f=125:t=o:w=1:g=3.50,alimiter=limit=0.95:attack=5:release=50:level=false:latency=true]
```

The file also carries `volume-gain=%5%-4.50`.

The limiter has a 0.95 linear ceiling, 5 ms attack/lookahead and 50 ms release.
Automatic makeup gain is off so it cannot undo attenuation; latency compensation
is on. Adjacent EQ bands overlap, so the headroom estimate is not an exact curve
maximum. This is a sample limiter, not a calibrated true-peak mastering tool.
See the [FFmpeg filter reference](https://ffmpeg.org/ffmpeg-filters.html#equalizer)
and [alimiter options](https://ffmpeg.org/ffmpeg-filters.html#alimiter).

## Live apply and failure

The existing mpv event thread replaces the entire `af` property. Rebuilding the
small fixed graph also supports adding/removing zero bands, bypass and the
conditional limiter, without maintaining a second labelled-filter command path.
It does not reload or seek the track. Slider changes coalesce to one replacement
per 100 ms, retaining the last value. The Studio bypass switch bypasses that
throttle; the event thread checks pending work within about 20 ms.

Each playlist entry carries its own normalization option and mpv restores it on
native transitions. Live Studio writes contain no track identity or loudness;
track changes need no graph reapply. External mpv config/scripts are disabled.
Native logs are classified into outcome kinds, never forwarded.

Every `af` write, including fallback, has an increasing attempt generation and
the generation of the Studio intent it applies. The sole event reader drains
queued native events before a new write; errors in that batch belong to the
most recent applied attempt, not a newer pending edit. mpv logs do not contain
native generation IDs. If a newer edit is pending, the old error leaves it
eligible for one coalesced apply. Only failure of the newest attempted intent
latches bypass, writes an empty global `af` once and shows:

> Equalizer couldn't be applied — playing without it

Settings and per-file normalization remain intact. Playback continues when the
empty-graph fallback is accepted. If even that fallback fails, an outcome-only
warning is recorded; there is no retry loop. An explicit sound-setting change,
including toggling off/on, permits another attempt. The fallback latch applies
to subsequent tracks too; preset-name-only VM changes do not retry processing.

## Persistence and verification

`[audio_studio]` stores enabled, preamp, ten bands, prevent_clipping,
selected_preset and user_presets. Active gains are clamped and rounded on load;
nonfinite values become zero. Invalid presets are discarded independently,
duplicates are rejected, and valid presets survive malformed siblings. Atomic
saves serialize current typed settings and retain the loaded Last.fm/DJ-provider
secrets, following the existing settings behavior. Unknown keys are not merged
back. Deleted user presets and cleared fields remain deleted after reload.

Tests cover file-option invariants, graph stage ordering, validation, preset commands,
atomic persistence, coalescing, fallback, a 1200×640 logical software window at
175% scale, and generated local signed-16 PCM through real libmpv with `ao=null`
and float `ao=pcm` rendering. Native regressions force a transition at the live
write boundary and deliver an initialization error after a newer edit. Rendered
RMS comparisons allow 0.1% relative error against the legacy lavfi attenuation,
including volume 15 / −11 dB and volume 100 / −4.5 dB.
The ignored `studio_release_measurement` test records comparative process CPU,
live-apply time, position deltas, `audio-reconfig` events and underruns. Its
fixed-work samples compare signed-16 bypass (the verified default output for
this fixture), float bypass and float full Studio over 600 media seconds per
sample, three rounds:

```powershell
cargo test -p ytm-player --release studio_release_measurement -- --ignored --test-threads=1 --nocapture
```

Local release measurement on 2026-10-26, vendored libmpv, 48 kHz mono signed-16
sine, `ao=null` (three fixed-work samples per row):

| Output / Studio | Mean process CPU per 600 media seconds |
| --- | ---: |
| Signed-16 / bypass | 78.125 ms |
| Float / bypass | 171.875 ms |
| Float / all ten bands | 963.542 ms |

Forcing float added 93.750 ms per 600 media seconds (about 0.016 percentage
points of one CPU core at real time); full Studio added 791.667 ms over float
bypass (about 0.132 points). These are synthetic, local measurements; short
real-time windows were too quantized/noisy to estimate the cost. Ten live edits
reached property readback in 5.538–10.978 ms (median 5.751 ms), with sampled
position deltas of 0–34.020 ms, one audio reconfiguration per edit and zero
classified underruns. Readback timing is not end-to-end output latency, and
position samples do not prove continuous audio.

Use a scratch TEMP/TMP directory for tests. The null output cannot establish an
audible-gap verdict. Real device listening and screen-reader smoke checks remain
manual checks; software-window tests never create a desktop window.

## Crossfade and gapless follow-up

This slice adds neither crossfade nor a new gapless implementation. Existing
single-player prefetch remains unchanged in purpose. True crossfade needs two
overlapping decoders/streams, a mixing stage and timed gain envelopes; changing
an equalizer does not supply these.

A future slice needs an explicit dual-stream lifecycle and cancellation policy,
per-stream normalization/EQ before mixing, combined headroom, sample-clock
alignment and buffering, seek/pause/skip behavior during overlap, output-device
reconfiguration, and queue/history/scrobble attribution without duplicate plays.
Gapless verification should include encoder delay/padding and sample-continuity
fixtures across formats and device sample rates. Measure CPU, memory, latency
and acoustic transitions before promising seamless behavior.
