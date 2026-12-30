# Review and delivery

## Compare on the screen

Name each version in plain language. Share the link returned by `present_review`. The person can mark the current position, drag on the waveform and choose **Mark selected range**, or send a comment alone. Selecting a saved range brings back its version and replay controls. Each waveform is scaled to its own peak for navigation.

**Draft saved** means the person can come back to the draft. **Send to AI** sends the current marks and text together. After **Sent**, the person can ask you to read them in the conversation. The page does not start a model turn. Later edits stay in a new draft. If the connection drops, keep the page open and use **Retry save** or **Check delivery** as prompted. If another window edited the draft, let the person compare both copies and choose which to keep.

With several versions the screen matches their loudness unless the person turns that off, so an overall level change will not be heard there: say so when level is the change. For a loop, present a render with two or more passes; **Repeat loop** then returns without a gap.

## Loop files for a game

A game or player that repeats a whole WAV needs `render_batch` with `spans: [{"kind": "loop"}]`: the loop region with the decays of its own end already ringing at the start, and no tail. Decays longer than the loop, such as a long delay, are included from every earlier pass. Deliver the introduction as an excerpt `[0, loop_start)` with `tail: "cut"`. A `full` render with a cut tail loses those decays at the return and is audibly quieter there.

## Investigate feedback

Read new marks with `read_feedback`, continuing from the last cursor. Inspect the marked revision, loop pass, surrounding notes and other voices. A mark near a repeated section may concern the loop return rather than the note under the cursor.

Marks on source renders (`read_feedback` with `source`) give the source tick, seconds and the retained note-on events held there on each MIDI port receiver, by `inspect_midi` event ID, with whether the key or a pedal holds them. They name no revision or voice. If you later edit a project imported from that source, record how you related the mark to it through the source tick; that link is your interpretation. Exporting that project carries the source reviews and their WAVs, and `import_project` restores them with the source in a fresh workspace.

When the person names a time in words ("at 0:05"), convert it to a sample of the render they heard and attach it as a mark. If `record_feedback` refuses with `mark_outside_render`, the time lies beyond that render: never move, clamp or shorten the mark to make it fit. Record their words verbatim without the mark, tell them the render's length (`length_samples` / `sample_rate`, and where the music ends before the tail), and ask them to mark the spot again on the listening screen or name a time within it. A spoken range that starts inside the render but ends after it is the same case: keep the words, report the length, and ask whether they meant the passage up to the end. You may say which events lie near the end as candidates, labelled as your reading, not as their mark.

Store conversational remarks verbatim with `record_feedback`. Attach the feedback ID and your hypothesis to the edit. Preserve the original scope and protections. Compare revisions to check what changed, and render the same layout before and after for an audio comparison.

Present previous and revised candidates together when that helps the person judge the fix. Marks remain observations until the person confirms the result. After reconnecting, retry the original `present_review` request with the same job ID and arguments to recover a live URL. In CLI mode, a null URL means the review server is not running: start `tunemend review` in the same workspace, keep it alive, then retry that request for the listening link.

## Measure the question you are asking

Project/source previews and batch renders report `levels`; a `warnings` entry (`integer_clipping`, or `samples_over_full_scale` for float) means samples exceed full scale. Rendering never automatically rescales: add headroom with a fader, master volume or master limiter in a new revision, not by changing MIDI. Check candidate clipping, peak headroom, intended silence and tails with `measure_audio`. Choose loudness for the use case; avoid making an alternative seem better merely by making it louder. A null measurement can mean silence or too little audio for its window, not a failed render.

Use spectra and isolated voices to investigate balance. Reference waveform cycles are zero-mean, but finite renders can have a nonzero mean from partial cycles, envelopes or processing. Investigate persistent DC across longer ranges and isolated voices; also check chip instruments, audio clips and older renders. Unipolar chip models can carry DC; consult `spectrum.dc_removed` when present rather than treating that energy as musical bass. The [chip reference](psg.md#limits) describes those models.

For pitch, render a single line or chip channel before measuring. A chord's common period can be reported as a note nobody plays. Treat low-confidence estimates and short transition runs as uncertain; verify them in a longer isolated passage.

Use `compare_audio` with identical layouts and zero alignment offset unless the starts actually differ. To check one recorded channel against a mono export, set zero-based `channel` on that audio input; omit it to keep all channels. `identical` checks length and samples; `overlap_identical` only covers shared samples. A low gain-matched residual with a nonzero gain difference indicates a change mainly in level.

For a loop seam, render three passes. From the returned timing, let I be intro seconds and L loop seconds. Compare pass 2 (`I + L` to `I + 2L`) with pass 3 (`I + 2L` to `I + 3L`) in the same render. Both include the previous pass's tail. Report remaining differences and where they occur; equality establishes repeatability, not musical quality. A loop that is not a whole number of samples long shifts each pass by a fraction of a sample, which leaves a residual on bright sounds without any audible seam; judge the seam by the step from the last to the first sample against the steps inside the file. Comparing passes 1 and 2 also reveals the intro-to-loop transition.

Measurements describe the rendered model. Say whether you actually listened, and keep target playback claims tied to runtime evidence.

## Stems and regions

Use `render_batch` for sections, stems and delivery formats. Read `sum_check`: coverage, rounding and approximated processing determine whether stems reconstruct the mix. Pre-master stems sum before master processing, so they need not match the delivered master.

Prefer float stems when they will be summed or processed. Integer files round independently; inspect encoded rounding and clipping results. Skip silent stems in the handoff unless they serve an explicit layout requirement.

Authored-note excerpts retrigger notes at their start; they are not exact crops of a full mix. Source-backed MIDI uses preroll. For continuity checks, measure ranges within one full render.

Section renders normally include decay tails. Choose `tail: "cut"` for files that must end exactly at a boundary, and disclose any abrupt cutoff. Use named copies for a person opening the folder; retain the report's mapping to render IDs.

## Export and resume

`export_project` delivers MIDI, an editable bundle, a report and selected audio. Inspect its MIDI/bundle readback results and `not_in_midi` information. Report the profile actually checked separately: export does not run constraint checks.

After interruption, retry `export_project` with the same workspace, arguments and job ID. Leave the folder and its temporary sibling untouched. A prepared delivery can finish on retry even if the project has advanced. If the files have changed, preserve them. Use a fresh job ID and new folder for a new export, specifying the intended revision.

Choose the audio and record policy together:

- For a self-contained selection, use `render_audio: "listed"`, the required `render_ids` and `render_records: "delivered"`. Include every render referenced by a presentation or feedback mark.
- For complete review history, keep all render records. Omitting their WAVs then requires an explicit missing-audio policy on import.
- Keep referenced source data and objects unless the receiver already has them. A bundle depends on those bytes for later edits.

For missing WAVs, `missing_renders: "regenerate"` restores all and checks recorded hashes. Alternatively use `missing_renders: "without_audio"` with selected `regenerate_renders`; presented renders must be included. Later `render_batch` regeneration restores a recorded render without changing its settings. A hash mismatch is a failed restoration, not a reason to silently replace history.

When renders take too much disk space, `discard_render_audio` in the `audio` group deletes the WAVs of renders that were never presented or marked and are not of the head revision. That includes loop files and stems of earlier revisions, so export what the person wants to keep and ask first; records stay and `regenerate_renders` restores the audio. Audio this version cannot make again is kept (`kept_not_restorable`); delete it with `allow_permanent_loss` only when the person agrees. Afterwards export with `render_audio: "presented"` or `"listed"`; the default delivers every render and refuses while one has no audio.

A project imported from original MIDI keeps those bytes in its bundle. After `import_project`, its result's `midi_source.source` is the same source ID as when it was first loaded, now loaded in this workspace: `export_midi_source` returns the exact original, and `inspect_midi` and source `render_preview` work without calling `load_midi` again.

Inspect `regenerated_checks`: older records without a hash can only receive a length check. If you instead render anew from the composition, describe it as a new render.

Give the person the usable files and a short account of changes and remaining limits. Keep diagnostic renders out of the delivery unless needed for continued review.
