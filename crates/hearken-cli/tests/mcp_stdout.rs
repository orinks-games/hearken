//! `hearken mcp` writes only JSON-RPC to stdout.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};

use serde_json::Value;

#[test]
fn mcp_stdout_stays_json_with_a_stale_prism_dir() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("games");
    fs::create_dir_all(root.join("cave/src")).unwrap();
    fs::write(root.join("cave/Cargo.toml"), "[package]\n").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_hearken"))
        .arg("mcp")
        .arg(&root)
        .env("PRISM_LIB_DIR", dir.path().join("gone"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for ask in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"test_game","arguments":{"game":"cave"}}}"#,
    ] {
        writeln!(input, "{ask}").unwrap();
    }
    // Tool calls are answered on threads, so read them before closing.
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut lines = Vec::new();
    for _ in 0..2 {
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        lines.push(line);
    }
    drop(input);
    child.wait().unwrap();
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).unwrap();
    lines.extend(rest.lines().map(|l| format!("{l}\n")));
    let stdout = lines.concat();
    let replies: Vec<Value> = stdout
        .lines()
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|e| panic!("not JSON-RPC: {line:?}: {e}"))
        })
        .collect();
    assert_eq!(replies.len(), 2, "{stdout}");
    assert!(replies.iter().all(|r| r["jsonrpc"] == "2.0"), "{stdout}");
    let text = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("PRISM_LIB_DIR names") && text.contains("Building Prism from source."),
        "{text}"
    );
}
