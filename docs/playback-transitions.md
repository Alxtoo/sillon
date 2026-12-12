# Playback options

Open **Playback options** below the player volume control. Both features start
off, stay active in the mini player, and reset on account change or exit.

- **Sleep timer** counts elapsed time, including manual pauses. Choose 15, 30,
  45 or 60 minutes to fade over the last ten seconds and pause. Select **Off**
  to cancel or choose another time to restart the timer.
- **End** targets the current queue entry, even when two songs have the same
  title or video ID. It fades over the final ten seconds and pauses at natural
  completion. The next entry, if any, loads paused. Skipping or replacing the
  song cancels End. Seeking changes how much time remains.
- **Fade between tracks** fades out over three seconds and fades in over three
  seconds on automatic changes, including repeat. The two songs play in sequence
  through the existing gapless player. They do not overlap. Manual skips start
  normally. Seeking cancels an incoming fade.

Track-based fades use at most half the song per ramp. Unknown lengths can
prevent a fade-out, but End still pauses on completion. When two fades coincide
the quieter level wins. Temporary gain is relative to each file's normalization
and leaves volume, mute, EQ and saved settings alone.
