//! Deterministic ACP stdio server used by `acp_native_test.rs`.
//!
//! It records argv/cwd/stdin/stdout in the working directory, advertises `loadSession`
//! (unless `--no-load`), replays its history on `session/load` (unless `--reject-load` /
//! `--ignore-load`), and delays `session/load` replies when `--slow-load` is passed. It
//! branches on markers in the prompt text: `WAIT` keeps the turn open
//! until `session/cancel`, `CRASH` exits without answering `session/prompt`, `REJECT_META`
//! sends metadata updates then rejects the prompt, and `MISSING_STOP` answers without a
//! `stopReason`.

use std::io::{BufRead, Write};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::fs::write(
        "argv.json",
        format!(
            "[{}]",
            args.iter()
                .map(|arg| format!("\"{}\"", escape(arg)))
                .collect::<Vec<_>>()
                .join(",")
        ),
    )
    .unwrap();
    std::fs::write(
        "cwd.txt",
        std::env::current_dir().unwrap().display().to_string(),
    )
    .unwrap();
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("stdin.log")
        .unwrap();
    let mut copy = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("stdout.copy")
        .unwrap();
    let load_supported = !args.iter().any(|arg| arg == "--no-load");
    let reject_load = args.iter().any(|arg| arg == "--reject-load");
    let ignore_load = args.iter().any(|arg| arg == "--ignore-load");
    let slow_load = args.iter().any(|arg| arg == "--slow-load");
    let bad_version = args.iter().any(|arg| arg == "--bad-version");
    let stdin = std::io::stdin();
    let mut active_prompt: Option<String> = None;
    let mut history: Vec<String> = Vec::new();
    let mut emit = |body: &str| {
        let bytes = format!("{body}\n");
        std::io::stdout().write_all(bytes.as_bytes()).unwrap();
        std::io::stdout().flush().unwrap();
        copy.write_all(bytes.as_bytes()).unwrap();
        copy.flush().unwrap();
    };
    for line in stdin.lock().lines() {
        let line = line.unwrap();
        log.write_all(line.as_bytes()).unwrap();
        log.write_all(b"\n").unwrap();
        log.flush().unwrap();
        let id = field(&line, "\"id\":");
        if line.contains("\"method\":\"initialize\"") {
            let version = if bad_version { 2 } else { 1 };
            emit(&format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{\"protocolVersion\":{},\"agentCapabilities\":{{\"loadSession\":{}}},\"agentInfo\":{{\"name\":\"mock-acp\",\"version\":\"1\"}}}}}}",
                id.unwrap_or("1"),
                version,
                load_supported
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
            if ignore_load {
                continue;
            }
            if slow_load {
                // Longer than the old 5 s ordinary response bound, inside the dedicated
                // staged-load bound.
                std::thread::sleep(std::time::Duration::from_millis(5_500));
            }
            if reject_load {
                emit(&format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"error\":{{\"code\":-32000,\"message\":\"load refused\"}}}}",
                    id.unwrap_or("4")
                ));
                continue;
            }
            for update in &history {
                emit(update);
            }
            // Deliberately empty success result: the session id was supplied by the request.
            emit(&format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{}}}}",
                id.unwrap_or("4")
            ));
        } else if line.contains("\"method\":\"session/prompt\"") {
            let rid = id.unwrap_or("5").to_owned();
            if line.contains("CRASH") {
                let update = "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"partial\"}}}}".to_owned();
                emit(&update);
                history.push(update);
                std::process::exit(7);
            }
            if line.contains("REJECT_META") {
                for update in [
                    "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"available_commands_update\",\"availableCommands\":[]}}}",
                    "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"current_mode_update\",\"currentModeId\":\"code\"}}}",
                    "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"plan\",\"entries\":[]}}}",
                ] {
                    emit(update);
                    history.push(update.to_owned());
                }
                emit(&format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{rid},\"error\":{{\"code\":-32000,\"message\":\"prompt refused\"}}}}"
                ));
                continue;
            }
            if line.contains("WAIT") {
                let update = "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"working\"}}}}".to_owned();
                emit(&update);
                history.push(update);
                active_prompt = Some(rid);
                continue;
            }
            let updates = [
                "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"Hello \"}}}}",
                "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"world\"}}}}",
                "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"tool_call\",\"toolCallId\":\"tool-1\",\"title\":\"Bash\",\"kind\":\"execute\",\"status\":\"in_progress\",\"rawInput\":{\"command\":\"echo hi\"}}}}",
                "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"tool_call_update\",\"toolCallId\":\"tool-1\",\"status\":\"completed\",\"rawOutput\":\"hi\\n\"}}}",
                "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"mock-session-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"DONE\"}}}}",
            ];
            for update in updates {
                emit(update);
                history.push(update.to_owned());
            }
            if line.contains("MISSING_STOP") {
                emit(&format!("{{\"jsonrpc\":\"2.0\",\"id\":{rid},\"result\":{{}}}}"));
            } else {
                emit(&format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{rid},\"result\":{{\"stopReason\":\"end_turn\"}}}}"
                ));
            }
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
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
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
