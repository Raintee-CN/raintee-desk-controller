//! Exercise the real stdio loop with isolated, missing state and no network.
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn web_bridge_lists_only_ssh_and_blocks_desktop_and_unavailable_calls() {
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let mut bridge = Command::new(env!("CARGO_BIN_EXE_lingkong-mcp"))
        .env("LINGKONG_MODE", "web")
        .env("LINGKONG_HOME", &root)
        .env("LOCALAPPDATA", &root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = bridge.stdin.take().unwrap();
    for req in [
        json!({"id":1,"method":"tools/list"}),
        json!({"id":2,"method":"tools/call","params":{"name":"cua_device_manage","arguments":{"action":"list"}}}),
        json!({"id":3,"method":"tools/call","params":{"name":"screenshot","arguments":{}}}),
        json!({"id":4,"method":"tools/call","params":{"name":"lingkong_ssh","arguments":{"action":"status"}}}),
    ] {
        writeln!(input, "{req}").unwrap();
    }
    drop(input);
    let output = bridge.wait_with_output().unwrap();
    assert!(output.status.success());
    let replies: Vec<Value> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 4);
    assert_eq!(
        replies[0]["result"]["tools"],
        json!([lingkong_mcp::ssh::schema()])
    );
    assert_eq!(replies[1]["error"]["code"], -32602);
    assert_eq!(replies[2]["error"]["code"], -32602);
    assert_eq!(replies[3]["result"]["isError"], true);
    assert!(
        replies[3]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("lingkongd")
    );
    assert!(!root.exists());
}
