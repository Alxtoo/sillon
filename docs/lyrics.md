# Synchronized lyrics

Open **Now Playing** for the current track and choose **Load lyrics (.lrc)**. Select a local UTF-8 LRC file for that recording. The system picker may show other files too. Sillon checks the extension and contents after selection.

Sillon highlights the current line between the previous and next lines. Before the first timestamp, only the upcoming line appears. Timing follows the player’s reported position, including pauses and seeks. Select a line to jump to its start, or use Tab and Enter or Space. A line stays readable when seeking is unavailable during loading, when the duration is unknown, or when the line starts at or beyond the end of the track.

Choose **Clear lyrics** to remove the words. Loading another file replaces the current lyrics only after successful parsing. Cancelling the picker or selecting an invalid file keeps the previous words. If needed, scroll down in Now Playing to see longer lines or Audio Studio.

## File format

Save this example as `sample.lrc` in UTF-8.

```text
[offset:+100]
[00:02.00]First light
[00:04.250][00:12.50]Silver rain
[00:08]
```

- Use minutes and two-digit seconds. Fractions are optional and accept one to three digits after a dot or a second colon. Use total minutes for long recordings.
- Multiple timestamps repeat the same text. Sillon sorts the times and keeps the last line for a duplicate timestamp. An empty timed line marks a break with ♪.
- The last `[offset:…]` applies to the whole file in signed milliseconds. Positive values advance the words, so the first line above starts at 1.90 seconds. Negative values delay them. Times before zero move to the start.
- Untimed lines and ordinary metadata are ignored. At least one timed line with words is required. Synchronization is per line. Word-level timing tags have no special meaning.
- Limits are 256 KiB per file, 4,096 timestamps, and 1,024 UTF-8 bytes per lyric line. A UTF-8 byte order mark is accepted.

## Privacy and lifetime

Sillon reads the selected file in the background. It does not search for lyrics online, send the text to a service, or save the file path or words to the app profile. You can collapse and reopen Now Playing for the same track. Changing the playing entry or account, losing the playback connection, or quitting the app discards the lyrics. Reopen the file to use it again.
