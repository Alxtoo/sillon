# Audio Studio

The Settings page and the expanded Now Playing view share the Audio Studio panel.
Each band spans −12 to +12 dB. The preamp spans −12 to +6 dB, so its zero tick
is one third of the way down. Dragging previews gain until release. Arrow keys
change gain by 0.5 dB. The Windows accessibility range exposes the same bounds
and step.

The output meter reads left and right peaks from this process’s active stereo
Windows audio session on visible playback updates. Each row has 28 segments
spanning −60 to 0 dBFS. The last lit segment marks the current peak. Pausing
clears both rows. If the session has no stereo reading, the label changes to
“Output unavailable” and the segments stay unlit.

At 900 px the Settings categories move above the panel so all eleven faders
fit. At smaller widths the band panel scrolls horizontally and reveals the
focused fader.
