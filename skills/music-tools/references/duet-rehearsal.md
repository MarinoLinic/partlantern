# Vocal duets and rehearsal arrangements

## Choose the musical target

- **Expressive transcription.** Keep recording time and support pitch motion with bends relative to the note start, in seconds and semitones. Mark uncertain voice identity and attacks.
- **Playable piano transcription.** Select stable pitch centers. Treat brief scoops and vibrato as part of a held key, and preserve supported reattacks, holds, and rests. Render a piano instrument and keep the observed phrasing.
- **Corrected rehearsal duet.** Establish the lead melody and score rhythm before inferring harmony. When the request is to sing in lockstep, give each retained harmony note the corresponding lead onset and release. Keep supported harmony rests. The rehearsal score can use a steady pulse and a short count-in.

## Isolate the voices and align the lead

1. Use the exact performance audible in the room recording. Run **mt duet-isolate RECORDING REFERENCE --vocal-model MODEL -o STEMS**. The full reference mix supplies the playback subtraction. The vocal model supplies a separate estimate of the lead. Check that waveform matches hold across the song. Compare residual correlation before and after subtraction in short windows, allowing for small microphone delays. Low average leakage can coexist with strong local leakage.
2. Run **mt duet-transcribe STEMS/lead.wav STEMS/harmony.wav --pitch-model MODEL --title NAME -o PROJECT.json** for a draft. Compare CREPE and RMVPE on the residual. Agreement strengthens a pitch reading. Voice attribution still requires checking the clean lead, especially at quiet unisons. For octave disagreements, look for the lower fundamental and odd harmonics. A stable duplicate of the lead contour in a quiet residual may be playback bleed.
3. For rehearsal, use a published score or preview to establish key, meter, and the written pulse. Read the actual vocal staff for ties, repeated syllables, and rests. Align bars and phrases to the isolated lead before matching individual notes. Check live pickups, repeated sections, and ad-libs against the recording. Secondary engravings may use a different meter grouping, transposition, or extra accompaniment heads. Check the staff and beat totals before using machine-read notation.

## Infer the harmony and verify the export

4. Look for stable pitch centers in the residue at the corresponding lead syllables. Compare neighboring intervals and repeats to distinguish an intended interval from a scoop, anticipation, or delayed entrance. Use the song's harmony and voice leading to settle weak evidence. Strong local evidence can support a different interval from other repeats. Flag editorial choices and retain rests where the singer drops out.
5. Keep source time and rehearsal time in the note ledger. Read the MIDI files back for pitch, order, note onsets and releases, tempo, meter, and independent tracks. When the two parts are meant to share rhythm, check every paired onset and release. MIDI tempo is in quarter notes. For example, a dotted quarter of 48 becomes quarter-note 72 with a separate 6/8 time-signature event. The current **mt score --beats** output uses a quarter-note denominator. Check the notation path separately if delivering a compound-meter score.
6. Use **mt video** or the desktop export for the established falling-note piano stage. Notes sound at key impact. Give each voice its own hue, and use **--colors solid** when a solid palette is desired. Inspect a rendered phrase that includes simultaneous attacks or a unison, then check the actual full export and its audio. Keep pitch-tracking agreement distinct from confidence in the arrangement.
