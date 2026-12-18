//! Deterministic ACP stdio server used by `acp_native_test.rs`.
//!
//! It speaks newline-delimited JSON-RPC 2.0, records argv/cwd/stdin/stdout in the working
//! directory, and branches on fixed markers in the prompt text (`WAIT` keeps the turn open
//! until `session/cancel`; `CRASH` exits without answering `session/prompt`).

use std::io::{BufRead, Write};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::fs::write("argv.json", format!("[{}]", args.iter().map(|arg| format!("\"{}\"", escape(arg))).collect::<Vec<_>>().join(","))).unwrap();
    std::fs::write("cwd.txt", std::env::current_dir().unwrap().display().to_string()).unwrap();
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open("stdin.log").unwrap();
    let mut copy = std::fs::OpenOptions::new().create(true).append(true).open("stdout.copy").unwrap();
    let stdin = std::io::stdin();
    let mut active_prompt: Option<String> = None;
    for line in stdin.lock().lines() {
        let line = line.unwrap();
        log.write_all(line.as_bytes()).unwrap();
        log.write_all(b"\n").unwrap();
        log.flush().unwrap();
        let mut emit = |body: &str| {
            let bytes = format!("{body}\n");
            std::io::stdout().write_all(bytes.as_bytes()).unwrap();
            std::io::stdout().flush().unwrap();
            copy.write_all(bytes.as_bytes()).unwrap();
            copy.flush().unwrap();
        };
        let id = field(&line, "\"id\":");
        if line.contains("\"method\":\"initialize\"") {
            emit(&format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{\"protocolVersion\":1,\"agentCapabilities\":{{}},\"agentInfo\":{{\"name\":\"mock-acp\",\"version\":\"1\"}}}}}}",
                id.unwrap_or("1")
            ));
        } else if line.contains("\"method\":\"session/new\"") {
            emit(&format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{\"sessionId\":\"mock-session-1\",\"models\":{{\"currentModelId\":\"model-x\",\"availableModels\":[{{\"modelId\":\"model-x\",\"name\":\"Model X\"}}]}}}}}}",
                id.unwrap_or("2")
            ));
        } else if line.contains("\"method\":\"session/set_model\"") {
            emit(&format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{}}}}",
                id.unwrap_or("3")
            ));
        } else if line.contains("\"method\":\"session/load\"") {
            emit(&format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{\"sessionId\":\"mock-session-1\"}}}}",
                id.unwrap_or("4")
            ));
        } else if line.contains("\"method\":\"session/prompt\"") {
            let rid = id.unwrap_or("5").to_owned();
            if line.contains("CRASH") {
                emit("{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"partial\"}}}}");
                std::process::exit(7);
            }
            if line.contains("WAIT") {
                emit("{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"working\"}}}}");
                active_prompt = Some(rid);
                continue;
            }
            emit("{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"Hello \"}}}}");
            emit("{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"world\"}}}}");
            emit("{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"tool_call\",\"toolCallId\":\"tool-1\",\"title\":\"Bash\",\"kind\":\"execute\",\"status\":\"in_progress\",\"rawInput\":{\"command\":\"echo hi\"}}}}");
            emit("{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"tool_call_update\",\"toolCallId\":\"tool-1\",\"status\":\"completed\",\"rawOutput\":\"hi\\n\"}}}");
            emit("{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"DONE\"}}}}");
            emit(&format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{rid},\"result\":{{\"stopReason\":\"end_turn\"}}}}"
            ));
        } else if line.contains("\"method\":\"session/cancel\"") {
            if let Some(rid) = active_prompt.take() {
                emit(&format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{rid},\"result\":{{\"stopReason\":\"cancelled\"}}}}"
                ));
            }
        }
    }
}

fn field<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let start = line.find(prefix)? + prefix.len();
    let rest = &line[start..];
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

fn escape(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            other => out.push(other),
        }
    }
    out
}
