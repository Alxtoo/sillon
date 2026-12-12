# Resume and queue Undo

**Resume last session** appears on Home after the player confirms that the
saved track has loaded paused. It shows the song and saved position. Press it
to continue that play. Seeking, starting playback elsewhere, a playback
failure or an account change dismisses the offer. An ordinary pause does not
create a new offer.

**Undo** in Up next reverses the latest move, removal, clear, add or play-next
edit, including when the list is empty. It leaves the current song and position
alone. Shuffled and original order are restored together. New radio suggestions
stay at the end unless the restored queue already contains that video.

Another edit replaces the previous Undo. Changing the current play, shuffle
or repeat mode, changing DJ mode, accepting a DJ append or switching accounts
retires it. Both controls use one-use tokens and the existing queue persistence.
No undo history or new settings are written to disk.
