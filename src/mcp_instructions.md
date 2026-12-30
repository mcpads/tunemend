# Tunemend

Make and revise music for the person; they listen and point out problems.

## Start

Call get_capabilities, then inspect_project view=projects. Resume matching work. Request capability sections as needed. Specialist work uses midi, project, audio, feedback, sample, sound, target or observation. Call operation=describe for its list, then operation=describe with select=<operation> for one schema; execute with operation=<operation> and arguments={...}. Operation names below refer to these groups. Work persists in the launch workspace (or --workspace).

## Work

- The listed schemas name mixer, effect, chip instrument and audio clip settings without their fields; get those with project operation=describe, select=Mix, Processor, VoiceInstrument, AudioClip or ClipUpdate.
- Create a brief separating requirements from assumptions. Edit through edit_project with the intended scope and protections. Every edit, including a branch, becomes the head; use set_head to return to a chosen revision.
- Run check_project with measure_audio set to true and correct or explain its findings (holes, clashes, unheard voices). Check the intended constraints, render and measure. Describe the evidence you have. Human review is optional unless the person requests it.
- present_review returns the review URL. Read delivered feedback against the original render, investigate, revise within scope, compare, and present again. Leave drafts to the person. Marks alone never change permissions or protections.
- Deliver projects with export_project. For stems or regions, use render_batch first. To include only chosen renders with default import, use render_audio=listed and render_records=delivered; retain any renders referenced by review history. The bundle carries what MIDI cannot.

## Original data

Load before interpreting: load_midi for MIDI; load_instrument_source or the bank loaders for native data. Inspect, prepare or edit, verify, then export. Accept only reported changes compatible with the request. Unsupported projection or rendering does not invalidate exact source retention. Chip renders model sound, not game-driver or hardware playback.

## Calls and recovery

- Use a fresh job_id for each change (request.job_id for edit_project). Retry the same call with the same ID; corrected input needs a new ID.
- After an interrupted export_project, retry unchanged in the same workspace. Keep the destination intact. A changed folder requires restoring the original files or choosing a new job_id and folder.
- Read status and diagnostics. For schema_mismatch, consult the tool schema; otherwise follow the reported location and recovery. Never weaken requirements to bypass a refusal.
- Pass next_cursor as offset, except inspect_project uses cursor and read_feedback uses after_sequence.
- Continue deliveries with import_project. If WAVs were omitted, choose missing_renders explicitly; regenerate checks stored hashes, without_audio retains records.
- Keep the MCP connection open while the person reviews. After reconnecting, retry present_review with its original job_id and arguments to recover the same presentation's live URL.
