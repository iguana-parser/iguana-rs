//! Tests of `iguana fmt`, which run the binary on files in a temporary
//! directory.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const UNFORMATTED: &str = "grammar T\n\nS = \"a\" #A | \"bb\" #B\n";
const FORMATTED: &str = "grammar T\n\nS\n  = \"a\"     #A\n  | \"bb\"    #B\n";
const SYNTAX_ERROR: &str = "grammar T\n\nS = = \"a\"\n";
// The formatter does not support a comment inside a group.
const UNSUPPORTED_COMMENT: &str = "grammar T\n\nS = (\"a\" // c\n | \"b\")\n";

/// A directory for the files of the test `name`, empty at the start of the
/// test.
fn test_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, text).unwrap();
    path
}

fn fmt(args: &[&str], files: &[&Path]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_iguana"))
        .arg("fmt")
        .args(args)
        .args(files)
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_file_is_formatted_in_place() {
    let dir = test_dir("a_file_is_formatted_in_place");
    let file = write(&dir, "t.iggy", UNFORMATTED);
    assert!(fmt(&[], &[&file]).status.success());
    assert_eq!(fs::read_to_string(&file).unwrap(), FORMATTED);
    // The formatted file passes the check.
    assert!(fmt(&["--check"], &[&file]).status.success());
}

#[test]
fn the_line_width_is_an_option() {
    let dir = test_dir("the_line_width_is_an_option");
    let file = write(&dir, "t.iggy", "grammar T\n\nS\n  = \"aaaa\" \"bbbb\"\n");
    assert!(fmt(&["--line-width", "34"], &[&file]).status.success());
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "grammar T\n\nS\n  = \"aaaa\"\n      \"bbbb\"\n"
    );
}

#[test]
fn check_fails_for_an_unformatted_file_and_does_not_write_it() {
    let dir = test_dir("check_fails_for_an_unformatted_file");
    let file = write(&dir, "t.iggy", UNFORMATTED);
    let output = fmt(&["--check"], &[&file]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("t.iggy is not formatted"));
    assert_eq!(fs::read_to_string(&file).unwrap(), UNFORMATTED);
}

#[test]
fn a_grammar_that_cannot_be_formatted_is_an_error_and_is_not_written() {
    let dir = test_dir("a_grammar_that_cannot_be_formatted");
    let syntax_error = write(&dir, "syntax.iggy", SYNTAX_ERROR);
    let comment = write(&dir, "comment.iggy", UNSUPPORTED_COMMENT);
    let unformatted = write(&dir, "t.iggy", UNFORMATTED);
    let output = fmt(&[], &[&syntax_error, &comment, &unformatted]);
    assert!(!output.status.success());
    let stderr = stderr(&output);
    assert!(stderr.contains("syntax.iggy:3:5:"), "{stderr}");
    assert!(
        stderr.contains(
            "comment.iggy:3:10: the formatter does not support a comment in this position"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains("2 grammar files could not be formatted"),
        "{stderr}"
    );
    assert_eq!(fs::read_to_string(&syntax_error).unwrap(), SYNTAX_ERROR);
    assert_eq!(fs::read_to_string(&comment).unwrap(), UNSUPPORTED_COMMENT);
    // The other file of the run is still formatted.
    assert_eq!(fs::read_to_string(&unformatted).unwrap(), FORMATTED);
}
