# Every gate to pass before a hand-over is `just check`. Each recipe also runs on its own.

# List the recipes
default:
    @{{just_executable()}} --list

# Every gate before a hand-over, in order: test, lint, docs, wasm, rules
check: test lint docs wasm rules

# The workspace suite with the serde feature, then the core crate alone without it, then the
# workspace again with every net checking what it keeps against answers worked out afresh, then
# the core crate's `tokio` feature, its tests and its module's examples
test:
    cargo test --workspace --features serde
    cargo test -p petritype
    cargo test --workspace --features serde,petritype/check-kept-answers
    cargo test -p petritype --features tokio --test tokio
    cargo test -p petritype --features tokio --doc tokio

# Run the proptest suites deeply with kept-answer checks on (override cases via PROPTEST_CASES)
proptest *FLAGS:
    PROPTEST_CASES=${PROPTEST_CASES:-500} cargo test -p petritype -p petritype-runner -p petritype-layout --features petritype/serde,petritype-layout/serde,petritype/check-kept-answers --test proptest {{FLAGS}}

# Without serde, each crate that has the feature is checked in a run of its own, so that no
# other crate turns it on. petritype-activity's tests turn on the core's, for the example
# net they read; its docs run builds it with serde nowhere.

# Clippy with warnings denied, with serde and per crate without it, and on the core crate with
# its `tokio` feature; the formatting check
lint:
    cargo clippy --workspace --all-targets --features serde -- -D warnings
    cargo clippy -p petritype --all-targets --features tokio -- -D warnings
    cargo clippy -p petritype --all-targets --no-default-features -- -D warnings
    cargo clippy -p petritype-layout --all-targets --no-default-features -- -D warnings
    cargo clippy -p petritype-activity --all-targets --no-default-features -- -D warnings
    cargo fmt --all --check

# Format the workspace in place
fmt:
    cargo fmt --all

# The API docs with warnings denied, with serde and per crate without it, and the core crate's
# with its `tokio` feature
docs:
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --features serde
    RUSTDOCFLAGS="-D warnings" cargo doc -p petritype --no-deps --features tokio
    RUSTDOCFLAGS="-D warnings" cargo doc -p petritype --no-deps --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc -p petritype-layout --no-deps --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc -p petritype-activity --no-deps --no-default-features

# The runner, and the library with serde under it, as a browser build has them
# (`wasm32-unknown-unknown`, added once by `rustup target add`), clippy with warnings denied.
# The runner has no features of its own, and `check-kept-answers` changes no code that
# compiles, so one run covers them all.
wasm:
    cargo clippy -p petritype-runner --target wasm32-unknown-unknown -- -D warnings

# `rules/` is the same text as the Python library's, which holds the original. Compared when
# that repository is checked out beside this one and has the directory.
rules:
    @if [ -d ../petritype/rules ]; then diff -r ../petritype/rules rules && echo "rules: the same as ../petritype/rules"; else echo "rules: ../petritype/rules is not there, so the copy is not compared"; fi

# The firing benchmark of `dev-docs/BENCHMARK.md`, in release mode, which no gate
# runs: nanoseconds per firing as a table, and with `--json PATH` as JSON too, a
# relative path read from where `just` was started; `--case`, `--tokens`, `--runs`
# and `--repeats` narrow it
bench *FLAGS:
    INVOCATION_DIRECTORY="{{invocation_directory()}}" cargo bench -p petritype --bench firing -- {{FLAGS}}

# The many-nets benchmark of `dev-docs/BENCHMARK.md`, in release mode, which no gate runs:
# nanoseconds per call on one net among few and among many, unserved, served, and with a viewer
# listening; `--case`, `--served`, `--nets`, `--calls` and `--repeats` narrow it
bench-many-nets *FLAGS:
    cargo bench -p petritype-runner --bench many_nets -- {{FLAGS}}

# Report on free space, build output and dependencies; deletes nothing
housekeeping *FLAGS:
    @python3 scripts/housekeeping.py check --free-limit-gb 50 --cargo-limit-gb 40 --stale-limit-gb 5 {{FLAGS}}

# List the build output this Rust can never use again; --yes deletes it
housekeeping-clean *FLAGS:
    @python3 scripts/housekeeping.py clean {{FLAGS}}
