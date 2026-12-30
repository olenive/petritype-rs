# Working here
- Design first: a short spec agreed before code. Examples show a net running its own process.
- Commit messages: short plain subjects, no attribution trailers.
- Mind the disk. Rust build output and Linux containers run to hundreds of GB: check free space before heavy or parallel runs (`just housekeeping`), hold subagents to the same, and remove the containers, images, worktrees and scratch copies you made as soon as you are done.

# Code
- The core crate knows nothing of viewers or runtimes; serde-only things sit behind the `serde` feature.
- No global mutable state; pass configuration as values.
- Gates before hand-over: `just check` (the workspace suite with serde, the core crate alone and with `tokio`, clippy with no warnings, `cargo fmt --check`, `cargo doc` with `-D warnings`, clippy on the runner for `wasm32-unknown-unknown`, which the viewer builds for); `just` lists the recipes. CI runs the same `just check` on every push to `main` and every pull request, and a weekly RustSec advisory audit; Dependabot proposes crate and action updates.
- Conformance transcripts are shared with `../petritype`: change both runtimes together, re-record there, copy verbatim here.

# Tests
- Each crate's test files are modules of a few programs, `tests/program_<area>.rs`, so that the library is linked a few times and not hundreds. The crate's `Cargo.toml` lists every program; cargo looks for none itself, and `every_test_file_is_compiled` fails on a file no program names.
- To add a test file: write `tests/<name>.rs`, and add `mod <name>;` to the program of its area. Shared helpers are declared once, in the program: `use crate::support;` in the file, never `mod support;` or `#[path]`.
- To move a file written as a program of its own: turn each `mod support;`, and each `#[path = "…"] mod gate;` with its `#[allow]`, into `use crate::support;` or `use crate::gate;`, and add the `mod` line; the program declares the helper if it does not yet.
- A test that needs a process to itself (it sets a logger, a panic hook, an environment variable or the current folder, starts a program that could inherit another test's socket, or ends the process), or that expects its program's name in a message, is a `[[test]]` of its own in `Cargo.toml`, with the reason.
- One file's tests: `cargo test -p petritype --features serde --test choosing priority::`; without `--test`, every program is built and searched.

# Writing
- Plain English: technical terms yes, jargon no. Say what is true rather than what is not. Name the thing, never an issue number.
- Name a concept by the Petri net literature's term where one exists, and never use a term in a sense the literature does not give it. Check before coining a name; where no term exists, use plain words.
- Say each thing once. Put it where a reader will look for it, and point to it from elsewhere instead of saying it again. When you touch a markdown file, remove what it says twice, what the code now says and what another document already covers. Keep decisions with their reasons and what is still open.
- Write whole sentences that can be understood alone. A reader who knows the project's terms but did not follow the discussion must be able to say what the sentence means. It names who or what acts, what it does and when. If it allows or limits something, it says what follows from that.
- Make a file smaller by removing sentences it does not need, never by removing words from the sentences it does need.
  - Clipped: "The library may determine the holds in any way that produces the same holds and the same failures."
  - Clear: "This rule fixes which nets are held and which failure a step gives. It does not fix how the library works them out. Any way that gives the same holds and the same failures is allowed."
