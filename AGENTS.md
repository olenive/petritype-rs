# Working here
- Design first: a short spec agreed before code. Examples show a net running its own process.
- Commit messages: short plain subjects, no attribution trailers.
- Mind the disk. Rust build output and Linux containers run to hundreds of GB: check free space before heavy or parallel runs (`just housekeeping`), hold subagents to the same, and remove the containers, images, worktrees and scratch copies you made as soon as you are done.

# Code
- The core crate knows nothing of viewers or runtimes; serde-only things sit behind the `serde` feature.
- No global mutable state; pass configuration as values.
- Gates before hand-over: `just check` (the workspace suite with serde, the core crate alone and with `tokio`, clippy with no warnings, `cargo fmt --check`, `cargo doc` with `-D warnings`, clippy on the runner for `wasm32-unknown-unknown`, which the viewer builds for); `just` lists the recipes. CI runs the same `just check` on every push to `main` and every pull request, and a weekly RustSec advisory audit; Dependabot proposes crate and action updates.
- Conformance transcripts are shared with `../petritype`: change both runtimes together, re-record there, copy verbatim here.

# Writing
- Plain English: technical terms yes, jargon no. Say what is true rather than what is not. Name the thing, never an issue number.
- Name a concept by the Petri net literature's term where one exists, and never use a term in a sense the literature does not give it. Check before coining a name; where no term exists, use plain words.
- Keep the markdown files short. When you touch one, tidy it and shrink it where you can: say the same in fewer words without losing meaning, remove what the code now says, and keep decisions with their reasons and what is still open.
