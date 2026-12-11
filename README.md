# SP-404SX/A Wave Converter

A Rust desktop sample manager for an SP-404SX/A-formatted card or card copy.
This independent project is not affiliated with, endorsed by, or supported by
Roland Corporation.

**Back up the entire card before making changes.** Writing has been tested on
isolated fixtures, not verified on the sampler; compatibility is not guaranteed.
Do not modify the card concurrently with another program or remove it during an
operation.

![SP-404SX Wave Converter screenshot](assets/screenshot.png)

```sh
cargo run -- gui /path/to/card
```

## Sample editor

Select a pad and click **Edit** to open a waveform editor with some audio
tools you would normally need a DAW for:

![Sample editor with four separated tracks](assets/editor-tracks.png)

- **Stem separation:** split a sample into vocals, drums, bass and other with
  htdemucs. Each stem becomes its own track: mute it, delete it, preview the
  mix, keep the ticked tracks in the sample, or copy the mix or every stem to
  free pads.
- **Pitch change without tempo change:** each track's note is detected
  automatically (for example `A2`); pick a target note or a number of
  semitones and apply it to the ticked tracks, with undo.
- **Tempo change without pitch change:** set a target BPM for the beat grid and
  stretch the sample with Signalsmith Stretch.
- **Beat detection:** the classic onset-based detector, or a neural beat tracker
  (**Detect (AI)**, beat-this) for a more reliable BPM and grid.
- **Live looping preview:** the loop follows your selection as you drag its edges,
  without restarting. Drag the `[` `]` tabs on any track, or double-click a
  track to select all of it.
- **Save to pad** renders the sample as Preview plays it, and asks whether to
  trim to your selection when only part of the sample is selected.

![Stem, pitch and save controls](assets/editor-controls.png)

The AI features download their models on first use: about 85 MB for beat
detection into `~/.sp404sx-wave-converter/models`, and about 210 MB for stem
separation into the cache folder of the `stem-splitter-core` library. Analysis
runs on the CPU, so separating a long sample takes a while. Pitch and stem
results are approximate and depend on the material.

On Linux, build and install the application and desktop launcher with:

```sh
make
make install
```

The default install prefix is `~/.local`; use `make install PREFIX=/usr/local`
to choose another prefix, and `DESTDIR` for staged packaging. The GUI embeds
`assets/icon-256.png`, a resized copy of `icon.png`, which is also installed
for the desktop launcher. To regenerate it after changing `icon.png`, run
`magick icon.png -resize 256x256 assets/icon-256.png`. The GUI also embeds
`bg.png` as its background skin; rebuild after changing the image.

Use **...** to select the mounted card's root folder, or enter the path and
press Enter or refresh. The last successfully opened folder is remembered in
`$XDG_CONFIG_HOME/sp404sx-wave-converter/last-card-folder` (or
`~/.config/sp404sx-wave-converter/last-card-folder`) and reopened on startup.
A card path supplied on the command line takes precedence. Choose a bank, then
click an empty pad to import audio. To replace a sample, select its pad and use
**Import**; **Delete** removes the selected sample. Both replacement and
deletion require confirmation. **Clear** deletes every sample in the selected
bank (**Clear bank**) or on the whole card (**Clear all pads**), after
confirmation, and resets those pads' settings; empty pads are left as they are. Double-click an assigned pad to preview it;
click the playing pad or **Stop** to stop.

To copy or exchange samples, click **Copy** or **Exchange** (the SP-404SX's
CPY and CHG operations), pick the source pad, then the destination pad in any
bank, and press the blinking **REC** to confirm; **Cancel** or Esc aborts. Copy
needs an empty destination. Exchange swaps two occupied pads, or moves the
sample if the destination is empty. These operations retain the samples and
their pad settings.

## Export to library

The library is a set of folders under `LIBRARY` at the card root, for a sample
browser on the sampler that loads a library file onto a pad. Click **Library**,
type a folder name (or pick an existing folder from the list next to it), then
either press the pads to export, in any bank, and press **REC**, or click
**Files** to pick audio files. Press a chosen pad again to remove it; **Cancel**
or Esc aborts. The command line does the same:

```sh
cargo run -- export /path/to/card Drums kick.flac "Snare roll.mp3"
cargo run -- export /path/to/card "My pads" --pad A1 --pad B12
```

Each file becomes `LIBRARY/<folder>/<name>.WAV`, where `<name>` is the source
file's name without its extension (for a pad, its sample's name, such as
`A0000001`). The folders are created when needed, one level deep. Audio is
converted as for a pad import (up to 44.1 kHz, mono or stereo, 16-bit, or 8-bit
kept), but written as a plain PCM WAV with a standard 44-byte header and no
extra chunks, a file the sampler's own import accepts; the sampler converts it
when it loads it onto a pad. Library files hold no pad settings, so a loaded
file gets the defaults of the sampler's own import. Exporting never changes the pads, `PAD_INFO.BIN` or
anything under `ROLAND`.

Long names are fine. Names a FAT card cannot store are refused: the characters
`" * / : < > ? \ |`, control characters, a name starting with a dot, or ending
with a space or a dot. A file already in the folder (in any letter case) is only
replaced after you confirm it in the GUI, or with `--overwrite` on the command
line. All sources are converted before anything is written, so a failed
conversion leaves the library unchanged. Conversion is staged in a hidden
`.sp404sx-export-…` folder at the card root, removed when the export ends.

Select an assigned pad and click **Edit** to open its waveform in a separate
window. Main-window controls are disabled until the editor is closed; the main
window is not resized. On platforms without separate viewport support the editor
appears inside the main window. Drag to select a region, or enter frame
endpoints; use zoom and scroll for detail, and double-click a waveform to select
all of it. Drag the `[` and `]` tabs to refine the selection. **Preview** plays the
selection, or everything when nothing is selected; enable **Loop preview** to repeat
it. A looping preview follows the selection as you drag its edges, without
restarting. Preview plays through your sound card and does not reproduce sampler
effects.

Trim to the selection, delete it, or normalize the entire sample. The pad panel
shows channel and length and edits playback start/end in frames, gate, pad loop,
forward/reverse, and level (0–127). **Use selection for start/end** sets the
playback bounds without deleting audio. Pad loop is separate from loop preview;
preview does not simulate these pad settings. Balance is unavailable in the
known SX/A metadata. Unrecognized stored setting values are shown as unknown
and preserved.

Undo and redo apply to audio, playback bounds, and settings. **Save to pad**
requires confirmation; a settings-only save leaves the original sample file
and its name untouched and preserves unrelated metadata. Closing without saving
discards edits after confirmation. Editing requires `ffmpeg` and `ffprobe` and
supports 8- or 16-bit mono/stereo PCM at up to 44.1 kHz.

**Detect beats** estimates a constant-tempo grid between 70 and 180 BPM for
rhythmic audio of at least three seconds. It is not guaranteed accurate:
half/double-tempo ambiguity, weak transients, and changing tempo can make the
grid wrong. Check the waveform and adjust BPM and offset manually before
using beat snapping. Snapping applies to waveform selections and is turned
off after edits or undo/redo until the grid is checked again. Grid changes
do not modify the pad's stored tempo.

Editing keeps the decoded sample and audio-edit undo/redo copies in memory.
Long samples or many edits can use substantial memory; loading and saving run
synchronously and may temporarily freeze the window, while beat detection,
stem separation and pitch changes run in the background.

Import requires `ffmpeg` and `ffprobe` on `PATH` and accepts audio formats
supported by the installed FFmpeg. Audio is converted to WAV, preserving the
sample rate up to 44.1 kHz and mono or stereo channels; higher rates are
resampled to 44.1 kHz and multichannel audio is downmixed to stereo.
8-bit PCM is kept at 8-bit; other audio is converted to 16-bit PCM.
Lossy formats do not have a directly comparable PCM bit depth.
Compatibility with the sampler at rates below 44.1 kHz or at 8-bit has not
been verified. Imports reset the selected pad's
settings and set its tempo to 120 BPM; automatic tempo detection is not
implemented. Preview requires `ffplay` and applies the recorded start/end
offsets, but does not reproduce other sampler effects or pad settings.
Conversion runs synchronously and the window may be unresponsive during a
large import.

Besides `export`, the command line supports read-only listing and full-file
playback:

```sh
cargo run -- list /path/to/card A
cargo run -- play /path/to/card A 1
```

For a CLI-only build, use `cargo build --no-default-features`. Linux GUI builds
need the system libraries required by `eframe`/`winit` and a native file dialog
backend, plus the ALSA development files (`libasound2-dev` on Debian/Ubuntu) for
audio output and the clang headers (`libclang-dev`) used to build the time-stretch
bindings.

## Recovery and limitations

Writes are staged in `ROLAND/SP-404SX/SMPL/.sp404sx-converter-transaction`.
The program attempts to roll back failed renames and refuses further writes
if this directory is present. Multi-file updates are **not crash-atomic**:
power loss, disconnection, or cleanup failure can leave the card inconsistent
or a partially cleaned transaction. Stop using the card, preserve a copy of
the entire card and transaction directory, and restore the independent backup
if necessary. When present, `operation.txt`, `PAD_INFO.original`, and
`original.sample` may help inspect an interrupted operation; a clear keeps
each deleted sample under its own name until it finishes. Pad transfers use
`source.original`, `target.original`, and sample snapshots where applicable.
Do not assume all of these files survived. Do not remove the transaction
directory until the card has been checked or restored.

SP-404 CompactFlash conversion is not implemented: its source format and
destructive conversion behavior have not been verified. The card's tempo
detection and full hardware behavior likewise remain unverified.

## Format references

Sample layout follows the [SP-404SX sample format notes](https://gist.github.com/threedaymonk/701ca30e5d363caa288986ad972ab3e0)
and observations from a card. Pad metadata fields are informed by the
[PAD_INFO parser](https://raw.githubusercontent.com/uttori/uttori-data-tools/master/src/audio/sp404-padinfo.ts).
