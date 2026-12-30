# Tunemend

**Retro game music, made with an agent and refined through listening.**

An early release for agent-led music creation and revision.

Describe a scene. Your agent makes the music, gives you a listening page, and revises it when you point out what sounds wrong. You do not need a DAW or music theory.

## What would you like to make?

**A looping theme for your game**

> Make a quiet village theme with a clear melody and a warm bass line. It should loop without an awkward pause.

**A new arrangement of an existing MIDI**

> Keep this melody, but make the accompaniment softer and less busy.

**A short sound effect**

> Make a rising pickup sound. Bright and quick, with a gentle ending.

Your agent handles the notes, instruments, mix and files. You can start from a description or bring an existing MIDI, sample or supported chip instrument.

## Listen, point, ask for a change

Open the link your agent gives you. Choose **Mark this moment**, drag across the waveform to mark a passage, or write a comment on its own. Select a saved mark to revisit that version and replay the passage.

The page saves your draft automatically. Choose **Send to AI** when you're ready. After **Sent** appears, ask your agent to review the feedback in the conversation. If the connection drops, keep the page open and choose **Retry save** or **Check delivery** as prompted.

> The accompaniment gets in the way here.
>
> This ending feels too abrupt.
>
> Keep the melody. Try a softer sound underneath it.

Your agent can compare the old and new versions and bring back another preview. Earlier versions and their feedback stay available, so you can return to a direction you liked.

You can also describe a change directly in the conversation. You do not have to identify the note or know which control to adjust.

## Get started with your agent

Give your agent this request:

> Install Tunemend from https://github.com/mcpads/tunemend. Follow `skills/tunemend/references/install.md`, connect it to my MCP client, and verify actual tool calls. Then help me make a short looping theme.

The agent downloads the matching release, checks its checksum and verifies the connection. The [installation guide](skills/tunemend/references/install.md) also covers source builds. Packages are built and tested for macOS 26+ Apple Silicon, Linux x64 (glibc 2.35+) and Windows x64. Codex and Claude Code connect through MCP.

## Sounds

Every part starts with a built-in sound chosen for its instrument, including a drum kit. For an older console feel, ask for NES or Game Boy channels:

> Make the melody a Game Boy pulse with a little vibrato, and use noise for the drums.

Your agent can also reuse samples and FM patches from files you supply, and checks a song for gaps, clashing notes and parts that are too quiet before you listen.

## Take the result with you

Ask for a finished mix, a file that loops cleanly, separate stems, MIDI, or an editable project to continue later. Work is saved locally and survives a new conversation.

MIDI carries the notes and supported controls; the editable project also keeps Tunemend's instruments, effects and mix. Putting the result into a particular game still depends on that game's audio tools. A chip preview is not a promise of identical sound on the original console.

For agents: the [production skill](skills/tunemend/SKILL.md) covers creation, revision and delivery. Tool schemas provide the exact inputs.

## Development

Tunemend is written in Rust; `rust-toolchain.toml` selects the toolchain. Before sending a change, run:

```sh
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

Report a problem or propose a change through [issues](https://github.com/mcpads/tunemend/issues). Include the version, the request that failed and its response. Please do not attach game data you may not share.

## License

[MIT](LICENSE) © 2026 mcpads.
