# Partlantern

<img src="assets/music-tools.png" alt="" width="48">

Partlantern is a local desktop editor for arranging MIDI and audio, recording takes, playing installed VST3 instruments, and exporting piano videos. The desktop editor, transport, recorder, mixer, and video renderer are written in Rust.

Use [assets/music-tools.png](assets/music-tools.png) as the T3 Code project icon. The Windows executable embeds [assets/music-tools.ico](assets/music-tools.ico).

![Partlantern arrangement with project folders, MIDI clips, and note previews](docs/screenshots/editor.png)

## Use it

Install stable Rust and FFmpeg, then build from the checkout. The source is the primary distribution.

| System | First run |
| --- | --- |
| Windows | Run `Setup.cmd`, then open **Partlantern** from Start. The GNU Rust toolchain uses MSYS2 MinGW. `Open Partlantern.cmd` also launches the installed app. |
| macOS | Install the Xcode command-line tools, then run `cargo run --release --locked` from the checkout. |
| Ubuntu Linux | Install `libasound2-dev libxcb1-dev libxkbcommon-dev libwayland-dev libgl1-mesa-dev pkg-config`, then run `cargo run --release --locked` from the checkout. Use a desktop session with a file-picker portal. |

Windows is the verified desktop build. The macOS and Ubuntu instructions describe the source setup.

The checkout's projects live in `.local/projects/`. To use a different library, set `PARTLANTERN_WORKSPACE` to the folder containing `.local/projects/`. The desktop editor and Python CLI both read that setting. The desktop editor also accepts `--root PATH`. Without a checkout or workspace setting, a copied native binary uses the user's OS data directory. `cargo run --locked -- --library-status` reports the resolved library as JSON. Projects, recordings, scores, plug-in settings and caches belong in local storage.

For PDF, MusicXML and the optional analysis CLI, run `Setup.cmd analysis` on Windows. On macOS, install Cairo and PortAudio with `brew install cairo portaudio`. On Ubuntu, install `libcairo2 libportaudio2`. From the checkout, run `python3.12 -m venv .venv` and `.venv/bin/python -m pip install -r requirements.txt`, then use `.venv/bin/python music_tools_entry.py` for the analysis and export commands. Set `PARTLANTERN_SOURCE` to the code checkout if you keep the executable elsewhere or the app cannot locate the optional analysis tools. `PARTLANTERN_PYTHON` can point to a different environment.

If Python cannot find Homebrew Cairo on macOS, run `export DYLD_FALLBACK_LIBRARY_PATH="$(brew --prefix cairo)/lib"` in the terminal before launching Partlantern. On Windows, make Cairo available on `PATH` or set `CAIROCFFI_DLL_DIRECTORIES` to the directory containing the Cairo DLL. [CairoSVG installation](https://cairosvg.org/documentation/#installation)

For Basic Pitch transcription on macOS or Linux, also run `.venv/bin/python -m pip install --no-deps basic-pitch==0.4.0`. Partlantern uses the ONNX backend installed with the other companion dependencies.

- Double-click a project in the library to open it. Select a saved project and use **Move…** to file it under a collapsible folder. **File → Open project** opens a project JSON saved elsewhere. **File → Import MIDI or audio** opens MIDI or adds an audio clip.
- Press **Space** to play or pause. **Queue play** starts playback as soon as the first mix is ready. Click or drag in the numbered ruler to move the playhead. MIDI clips show a thumbnail of their notes. Click a clip to select it, or drag it to move it along the track. Its context menu includes split, duplicate, and delete.
- Drag across the **Loop** strip above the numbered ruler to select a range. Drag either end to trim it. Click **Loop** or press **L** to toggle looping. Right-click a clip or track for **Loop clip** or **Loop track**.
- Double-click a MIDI clip for the piano roll. **Open in window** detaches it. Double-click empty space in the roll to insert a note. Drag a note to move it or drag its right edge to resize it. Shift-click to add notes to the selection. Alt-drag bypasses snap. Use Ctrl+wheel to zoom around the pointer and the wheel to scroll pitches.
- Open the instrument selector under the track name. Choose a built-in voice, a local SoundFont, or an installed VST3 such as **KORG M1**. Playback continues at the current position. Built-in voices can switch from a short render around the playhead. VST3 instrument audio is reused for unchanged MIDI events and plug-in settings.
- **Ctrl+S** saves, **Ctrl+Z** undoes, and **Ctrl+Y** redoes. **Ctrl+E** toggles the selected clip editor.

![Piano roll with editable notes below the arrangement](docs/screenshots/piano-roll.png)

## Record and mix

1. Click **Record** or press **Ctrl+R**. The default input is the microphone selected by your operating system. Click **Input** for device, channel, backing, count-in, and loop-pass settings. **Finish take** saves the recording under **.local/takes/**. Save the project to keep the arrangement.
2. Double-click a vocal clip to open its waveform. Select a take and drag to mark a phrase. **Use phrase** places it on the track. **Vocal to MIDI** uses the existing companion tool.
3. Click **Reverb** for wet level, decay, room size, damping, width, and return level. Right-click a track for gain, pan, mute, solo, reverb send, and inserts. Playback and exports use the same mix.

## Export

**Export** opens a live preview. Press **Play** or drag the scrubber to review the project mix before saving. In **Portrait**, Piano Stage defaults to falling notes. In **Landscape**, notes travel left to meet the keyboard, with bass at the top and treble at the bottom. Each voice in a multitrack export has its own color. Choose **Gradient** for color changes on approach or **Solid** for a consistent note hue. Both full HD videos show the project title, playback progress, and pitch glides. Notes cast light across the keys and rim on impact. Use **Save MP4…** for video or **Other formats** for WAV, MP3, MIDI, and MusicXML.

Choose **Piano** or **Sheet music** under **Type**. For Piano, choose **Piano stage** or **Monochrome** under **Style**. Monochrome uses a halftone illustration and audio meters. Sheet music keeps staves horizontal in either orientation. **Notes** chooses gradient or solid tones. Once you choose a filename, the export dialog closes and the main status bar follows the job.

Printable PDF and sheet-music video use the same written parts, clefs and measure timing. Piano grand staves keep each hand readable. Secondary pizzicato tracks share the printed staff of their parent instrument. MusicXML preserves editable notation. Scores inferred from MIDI use a sixteenth-note grid and estimate articulation and note spelling. Keep the original score where its exact printed markings matter.

![Partlantern's printable score export controls](docs/screenshots/print-score.png)

[Download a nine-second piano export (469 KB MP4)](docs/demo/lantern-study.mp4) from a synthetic two-track arrangement.

![Falling notes meeting the keyboard in the export preview](docs/screenshots/portrait-export.png)
![Monochrome falling-notes preview with style and note finish controls](docs/screenshots/monochrome-portrait.png)
![Portrait sheet-music export preview](docs/screenshots/sheet-music-portrait.png)
![Landscape sheet-music export preview](docs/screenshots/sheet-music-landscape.png)

The Rust host scans standard VST3 locations on Windows, macOS, and Linux. Windows also scans `Desktop/VSTs/VST3`, including the OneDrive Desktop. Vendor plug-ins must match the operating system and CPU. Windows embeds the vendor editor. macOS and Linux offer a floating plug-in window where the plug-in supports it. The floating Linux editor uses X11 or XWayland. Keep any separate sample libraries where their plug-in expects them. For a moved project library, the app checks the corresponding `.local` location when a saved absolute asset path is missing. If an external plug-in moves, select its new location and check its preset. Completed mixes and instrument stems are reused from bounded local caches. A first render or a changed mix still opens the instruments.

- Click **Open VST** on an instrument track. For track inserts, right-click the track and open **Effects → Edit…**. For master inserts, open **Reverb → Effects → Edit…**.
- The editor opens with the vendor controls when available, a searchable **Parameters** view, and a playable piano beneath instruments. Click the keys or play the letter bindings while working in the vendor panel. Use **Fit window** to size the editor to the display. Scroll controls provide access to panels larger than the available screen.
- Start playback and change sounds in the plug-in editor to audition them in the arrangement. The mix crossfades to the draft once it is ready. **Cancel** or closing the editor restores the previous sound. Choose **Apply to project** to keep the change in the arrangement, then save the project to write it to disk. Electra Demo settings are audition-only.
- SWAM and Electra playback use the JUCE-based Pedalboard host in the analysis environment. For SWAM, use a nonzero Expression value or curve and check the plug-in's Transpose setting against sounding MIDI pitch.

![Partlantern plug-in parameter window](docs/screenshots/vst-parameters.png)

## Command line

Run **Setup.cmd analysis** to install the optional Python 3.12 tools for transcription, notation, and compatibility with earlier CLI scripts. These share project JSON with the Rust editor. PDF engraving also needs Cairo. Run these commands from the repository or call the wrapper by its full path. Output files are created only at new paths.

~~~powershell
.\bin\mt.cmd doctor --print-json
.\bin\mt.cmd demo --print-json
.\bin\mt.cmd transcribe clip.mp4 --title "First take" --print-json
.\bin\mt.cmd transcribe clip.mp4 --midi take-draft.mid --print-json
.\bin\mt.cmd transcribe recording.wav --engine neuralnote --midi recording.mid --print-json
.\bin\mt.cmd list --print-json
.\bin\mt.cmd organize "first-take" --folder "Vocal studies" --print-json
.\bin\mt.cmd inspect "first-take" --notes --print-json
.\bin\mt.cmd export-midi "first-take" -o take.mid --print-json
.\bin\mt.cmd render "first-take" -o take.wav --print-json
.\bin\mt.cmd render "first-take" -o take.mp3 --print-json
.\bin\mt.cmd score "first-take" -o take.pdf --print-json
.\bin\mt.cmd video "first-take" --width 720 -o take.mp4 --print-json
.\bin\mt.cmd add-melody "first-take" melody.mid --offset 2.5 -o combined-project.json --print-json
.\bin\mt.cmd audio-devices --print-json
.\bin\mt.cmd add-audio "first-take" vocal.wav --offset 4 -o arrangement.json --print-json
.\bin\mt.cmd vocal-midi arrangement.json 1 -o with-melody.json --print-json
.\bin\mt.cmd mix arrangement.json mix-settings.json -o mixed.json --print-json
.\bin\mt.cmd edit arrangement.json clip-edits.json -o edited.json --print-json
.\bin\mt.cmd undo edited.json -o prior.json --print-json
.\bin\mt.cmd redo prior.json -o restored.json --print-json
.\bin\mt.cmd vocal-midi edited.json 1 --take 2 --range 4.8:6.6 -o phrase.json --print-json
.\bin\mt.cmd plugin-info 'C:/Program Files/Common Files/VST3/KORG/M1.vst3' --print-json
.\bin\mt.cmd plugin-info 'C:/Program Files/Common Files/VST3/KORG/M1.vst3' --native --print-json
.\bin\mt.cmd plugin-sound arrangement.json 1 --unit 0 --program 30 -o program-31.json --print-json
.\bin\mt.cmd plugin-sound arrangement.json 1 --preset Strings.vstpreset -o strings-project.json --print-json
.\bin\mt.cmd spectrum take.wav --at 3.2 --print-json
~~~

Use the `units` and their `programs` reported by `plugin-info --native` to find a program. Track numbers start at 1, and program indexes start at 0 within a unit. Plug-ins with private preset browsers may report generic slot numbers or omit the lists. A compatible `.vstpreset` can be loaded by path. `plugin-sound` writes a new project file with the selected sound and retains the previous project for undo.

**mt video** uses the same falling-note piano stage as the desktop editor. The default is 1080 × 1920 at 30 fps. A note sounds when it reaches the key. Use **--view sideways** for a landscape export, **--colors solid** for solid note colors, or **--wav** to supply an existing render. Run **Setup.cmd** to install or update the renderer. **mt audit PROJECT** checks for a persistent sub-octave below the lowest written chord pitch where source media and chord markers exist. **mt score take.mid -o take.musicxml** also accepts standalone MIDI.

Pass **--style monochrome** for the paper-and-ink layout. Combine it with **--view sideways** for landscape or **--colors solid** for solid ink tones.

Pass **--style sheet-music** for scrolling staves. Layout defaults to portrait. Pass **--view sideways** for landscape. The video uses the Bravura music font under the [SIL Open Font License](assets/fonts/Bravura-OFL.txt).

### Transcribe a sing-along

Use the same performance that was playing when the room recording was made. Music Tools matches the waveforms, places the reference on the recording timeline, and estimates how it sounded through the speakers and microphone before subtracting it. The two output WAVs share a timeline. An optional UVR model isolates the reference vocal from its backing instruments.

~~~powershell
.\bin\mt.cmd duet-isolate sing-along.mp4 original.m4a --vocal-model models/UVR-MDX-NET-Voc_FT.onnx -o stems
.\bin\mt.cmd duet-transcribe stems/lead.wav stems/harmony.wav --pitch-model models/small.onnx --title "Harmony practice" -o project.json
.\bin\mt.cmd export-midi project.json -o duet.mid
.\bin\mt.cmd video project.json --width 720 -o duet.mp4
~~~

The analysis runs locally with ONNX Runtime. Supply [UVR-MDX-NET-Voc_FT](https://huggingface.co/Anjok/model-repo/blob/048ddcf9a0db28453d71943c1e18a1e25291a642/UVR-MDX-NET-Voc_FT.onnx) for vocal separation and [onnxcrepe's small model](https://github.com/yqzhishen/onnxcrepe/releases/tag/v1.1.0) for note detection. To compare a second estimate, pass `--pitch-engine rmvpe --pitch-model models/rmvpe.onnx` with a [waveform-input RMVPE model](https://huggingface.co/Scicom-intl/rmvpe-onnx). Keep model weights and private recordings outside Git. Check the draft against the stems. Unisons, room echo, and quiet entrances can make some notes ambiguous.

### Tune selected vocal notes

Use `tune-vocal` to adjust an isolated mono or stereo WAV. Give it the time ranges and pitch shifts to apply. Fractional semitones work. For example, this edit raises a note by 35 cents.

~~~json
[{"start": 1.42, "end": 1.83, "semitones": 0.35}]
~~~

~~~powershell
.\bin\mt.cmd tune-vocal take.wav --edits pitch-edits.json -o tuned.wav
~~~

The command writes a new WAV of the same duration. It uses FFmpeg's Rubber Band filter with formant preservation and short boundary fades. The rest of the take stays at its original pitch.

**mt inspect --notes** reports clip numbers and note IDs for the current revision. **mt edit** accepts one JSON operation or an ordered array of operations. A batch is one undo step. Time values use timeline seconds. Track, clip, take, and note references are one-based. A note's `track` property in a note update uses the project format's zero-based track index.

~~~json
[
  {"op":"midi_clip","region":1,"action":"split","time":2.4},
  {"op":"audio_clip","track":1,"index":1,"action":"trim","time":1.8,"end":7.2},
  {"op":"comp","track":1,"take":2,"start":4.8,"end":6.6},
  {"op":"automation","kind":"audio","track":1,"parameter":"gain_db","points":[[4.8,-8],[5.1,-4],[6.6,-10]]}
]
~~~

For MIDI clips, use `create` with `region` set to the MIDI track number and `time` and `end` set to the clip boundaries. Use `move` or `duplicate` with the destination start in `time`, `split` with the cut in `time`, `trim` with `time` and `end`, `rename` with `name`, or `delete`. Audio clips support move, duplicate, split, trim, and delete. Use `{"op":"notes","changes":[{"note":3,"velocity":82}]}` to update existing notes. Set `delete` to true to remove a referenced note. Omit `note` and provide `start`, `end`, `pitch`, and optionally `velocity`, `track`, and `bends` to create a note.

The mix patch uses layer numbers starting at 1. Pan ranges from −1 to +1. Effect ratios range from 0 to 1, with feedback capped at 0.8. Export WAV or video to include the vocals and effects.

~~~json
{"midi":{"1":{"gain_db":-3,"reverb_send":0.24}},"audio":{"1":{"pan":-0.2,"gain_db":-6}},"master":{"reverb_return_db":-3,"room_size":0.72}}
~~~

Set an ordered `effects` array under a MIDI or audio layer or under `master`. Each slot has a `kind`, processor `settings`, and optional `bypass`. A `vst3` slot uses `vst` with `path`, optional `plugin_name`, `preset`, and normalized `parameters`. The MIDI layer's `instrument` accepts the same plugin assignment or `null` for its built-in voice. Omit a field to retain it.

For a VST3 assignment, `parameters` accepts a plug-in parameter name or its numeric ID as a string. Add an `automation` map using the same keys and arrays of `[timeline_seconds, normalized_value]` points in strictly increasing time order. Values range from 0 to 1. For example, `{"automation":{"Expression":[[0,0.45],[1.2,0.7],[2,0.5]]}}` swells a held SWAM note. To inspect native IDs, run `music-tools.exe --vst-parameters PLUGIN.json PARAMETERS.json` with the installed executable. The input can contain just `{"path":"C:/.../instrument.vst3"}`. Studio saves the plug-in's opaque state when you apply edits. Keep that state with its originating plug-in.

~~~json
{"master":{"effects":[{"kind":"bell","settings":{"cutoff_frequency_hz":350,"gain_db":-3,"q":1.2}},{"kind":"compressor","settings":{"threshold_db":-18,"ratio":3}},{"kind":"limiter"}]}}
~~~

## Project data

The project library lives under **.local/projects/**. Each project has a versioned **project.json** containing notes in timeline seconds, tracks, clips, take references, mix settings, edit history, chord markers, tempo, source provenance, and review notes. Older projects open with clips inferred from their existing tracks. A pitch curve is a list of **[seconds since note start, semitone offset]** pairs beginning at zero. MIDI import and export preserve the opening time signature and per-track sustain pedal events (CC64). VST3 rendering passes the pedal events to the instrument. Built-in playback approximates the extra ringing. Reference recordings and exports stay local. Move project media only after updating its path in the project JSON.

For a video URL, use the accessible source or save a local copy through your authorized browser workflow. Pass the URL as **--url** for provenance. The app works on the local media file.

## Accuracy

Basic Pitch uses the local ONNX model and produces a draft. Compare the draft to the actual source before relying on individual pitches from a dense mix. Displayed piano keys, audible bass, and independently bent notes can provide different evidence. Reconstructed notes can use different sounds without changing their timing or pitches.

### NeuralNote transcription

Use **`mt transcribe INPUT --engine neuralnote --midi OUTPUT.mid`** to run NeuralNote 1.1.0 directly on a local audio or video file. Omit **--midi** to save an editable project instead. This engine uses NeuralNote's feature model, CNN weights, and note decoder. It exports note starts, ends, pitches, and velocities. NeuralNote's piano-roll editing, quantization, and pitch-bend modes belong to its plug-in interface. For a reviewed range of one isolated singer, the companion Voice MIDI tool is often a cleaner starting point. Both engines can detect extra harmonics or split sustained notes.

The model cache is **%LOCALAPPDATA%/MusicTools/models/neuralnote-v1.1.0.zip**. The build command reads the pinned source through Git and needs the `onnx` Python package. The ordinary `mt` analysis environment runs the resulting model with its existing ONNX Runtime. On a new machine, run these commands from the Music Tools repository and substitute a local checkout path for `PATH_TO_NEURALNOTE`.

~~~powershell
git clone --depth 1 --branch v1.1.0 --filter=blob:none --no-checkout https://github.com/DamRsn/NeuralNote.git PATH_TO_NEURALNOTE
uv run --no-project --with "onnx==1.21.0" -m music_tools.neuralnote_model PATH_TO_NEURALNOTE
~~~

The CLI processes files locally. `--onset`, `--frame`, and `--minimum-ms` override the model's default .50, .30, and 125 ms settings. The default `mt transcribe` engine remains Basic Pitch. [NeuralNote v1.1.0 source](https://github.com/DamRsn/NeuralNote/tree/v1.1.0) · [Apache 2.0 license](third_party/neuralnote/LICENSE)

MIDI export gives simultaneous curved voices independent channels, with a ±48-semitone pitch bend range. The receiving instrument must honor that range. Built-in audio and the continuous pitch-roll video use the curves directly. Score export quantizes to a sixteenth-note grid and shows sustained landing pitches for expressive notes. Set **--beats 6** for a 6/4 score. Preserve the MIDI or project for the original timing, pedal events, and pitch curves.

FFmpeg handles media decoding and MP4 encoding, [Basic Pitch](https://github.com/spotify/basic-pitch) handles draft transcription, [Pedalboard](https://spotify.github.io/pedalboard/) hosts VST3 instruments, and [Verovio](https://book.verovio.org/) engraves MusicXML. PDF conversion requires Cairo available through CairoSVG. Audio and video inputs are limited to five minutes.

~~~powershell
.\.venv\Scripts\python.exe -m unittest discover -s tests
~~~

See [HANDOFF.md](HANDOFF.md) for the reconstruction workflow and [the installed skill source](skills/music-tools/SKILL.md) for agent use.
