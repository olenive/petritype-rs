//! Every file of this crate's `tests/` is compiled into a test program. Cargo
//! is told to look for no test file itself (`autotests = false`), so a file
//! that no `mod` line names would compile into nothing, and its tests would
//! never run. Each crate includes this module in one of its test programs.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The one folder whose files `trybuild` compiles, each a program of its own.
const COMPILED_BY_TRYBUILD: &str = "ui";

/// The paths of the `[[test]]` programs that `manifest`, a `Cargo.toml`, names.
fn programs(manifest: &str) -> Vec<String> {
    let mut inside = false;
    let mut paths = Vec::new();
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[[test]]";
        } else if inside && let Some(("path", value)) = setting(line) {
            paths.push(value.to_owned());
        }
    }
    paths
}

/// The key and the quoted value of a line `key = "value"`.
fn setting(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    Some((
        key.trim(),
        value.trim().strip_prefix('"')?.strip_suffix('"')?,
    ))
}

/// The files that the `mod name;` lines of `source` name, the source of
/// `file`. A line inside a block comment names none, nor does one indented,
/// which no test file here has.
fn named_by(file: &Path, source: &str, is_root: bool) -> Vec<PathBuf> {
    let folder = file.parent().expect("a file is in a folder");
    let is_mod_rs = is_root || file.file_name().is_some_and(|name| name == "mod.rs");
    let children = if is_mod_rs {
        folder.to_owned()
    } else {
        file.with_extension("")
    };
    let mut named = Vec::new();
    let mut given: Option<&str> = None;
    let mut in_comment = false;
    for line in source.lines() {
        if in_comment || line.starts_with("/*") {
            in_comment = !line.contains("*/");
        } else if let Some(path) = line.strip_prefix("#[path = \"") {
            given = path.strip_suffix("\"]");
        } else if let Some(name) = line
            .trim_start_matches("pub ")
            .strip_prefix("mod ")
            .and_then(|rest| rest.strip_suffix(';'))
        {
            let beside = children.join(format!("{name}.rs"));
            named.push(match given.take() {
                Some(path) => folder.join(path),
                None if beside.exists() => beside,
                None => children.join(name).join("mod.rs"),
            });
        }
    }
    named
}

/// `path` with its links and its `..` worked out, so that two ways to write
/// one file are equal.
fn settled(path: &Path) -> PathBuf {
    path.canonicalize()
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Every `.rs` file under `folder`, but for the ones `trybuild` compiles.
fn files_under(folder: &Path, into: &mut BTreeSet<PathBuf>) {
    for entry in fs::read_dir(folder).expect("the folder can be read") {
        let path = entry.expect("an entry of the folder").path();
        if path.is_dir() {
            if !path.ends_with(COMPILED_BY_TRYBUILD) {
                files_under(&path, into);
            }
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            into.insert(settled(&path));
        }
    }
}

#[test]
fn every_test_file_is_in_a_test_program() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = fs::read_to_string(folder.join("Cargo.toml")).expect("the crate's Cargo.toml");
    let roots = programs(&manifest);
    assert!(!roots.is_empty(), "Cargo.toml names the test programs");

    let mut compiled = BTreeSet::new();
    let mut twice = Vec::new();
    for root in roots {
        let root = settled(&folder.join(root));
        let mut waiting = vec![(root.clone(), true)];
        while let Some((file, is_root)) = waiting.pop() {
            // A helper is in several programs; a file of tests is in one.
            if !compiled.insert(file.clone()) {
                let source = fs::read_to_string(&file).expect("a file can be read");
                if source.lines().any(|line| line.trim() == "#[test]") {
                    twice.push(file);
                }
                continue;
            }
            let source = fs::read_to_string(&file).expect("a file can be read");
            waiting.extend(
                named_by(&file, &source, is_root)
                    .into_iter()
                    .map(|named| (settled(&named), false)),
            );
        }
    }

    let mut there = BTreeSet::new();
    files_under(&folder.join("tests"), &mut there);
    let left_out: Vec<_> = there.difference(&compiled).collect();
    assert!(
        left_out.is_empty(),
        "no test program compiles these files, so their tests never run: {left_out:#?}\n\
         Give each a `mod` line in one of the `tests/program_*.rs` of its crate, or a \
         `[[test]]` in Cargo.toml if it needs a process of its own (AGENTS.md, \"Tests\")."
    );
    assert!(
        twice.is_empty(),
        "more than one `mod` line compiles these files, so their tests run twice: {twice:#?}"
    );
}

#[test]
fn a_line_in_a_comment_names_no_file() {
    let source =
        "// mod one;\n/* mod two;\nmod three;\n*/\nmod four;\n#[path = \"a/five.rs\"]\nmod five;\n";
    assert_eq!(
        named_by(Path::new("/none/root.rs"), source, true),
        [
            PathBuf::from("/none/four/mod.rs"),
            PathBuf::from("/none/a/five.rs")
        ]
    );
}

#[test]
fn only_a_test_program_s_path_is_read_from_the_manifest() {
    let manifest = "[lib]\npath = \"a.rs\"\n[[test]]\nname = \"b\"\npath = \"tests/b.rs\"\n\
                    # path = \"tests/c.rs\"\n[[bench]]\npath = \"d.rs\"\n";
    assert_eq!(programs(manifest), ["tests/b.rs"]);
}
