//! Runs the program itself, as far as it gets without a headset.

use std::io::Write;
use std::process::{Command, Stdio};

/// Gives `apply` something that it refuses before it looks for a headset.
fn refused(read_errors: bool) -> (Option<i32>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_earcup"))
        .args(["apply", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if !read_errors {
        drop(child.stderr.take());
    }
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(br#"{"factory_reset": true}"#).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    (output.status.code(), text)
}

#[test]
fn errors_are_json_too() {
    let (code, text) = refused(true);
    assert_eq!(code, Some(2));
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["error"]["kind"], "invalid");
}

/// As when the window that started it is closed: it must not stop halfway.
#[test]
fn it_goes_on_when_nobody_reads_the_messages() {
    assert_eq!(refused(false), refused(true));
}
