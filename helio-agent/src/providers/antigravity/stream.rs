//! Reading agy's `--output-format stream-json`: its words, the calls it
//! refused itself, the tokens, and the result or what went wrong. The
//! lines' shapes are agy 1.5.21's.

use serde_json::Value;

use super::TOOL_PREFIX;
use crate::providers::RunEvent;

/// What a run's stream-json says, read line by line.
#[derive(Debug, Default)]
pub(super) struct Stream {
    /// The conversation, from the first line.
    pub(super) conversation: Option<String>,
    /// The words of the response being written, and its step.
    step: u64,
    text: String,
    /// The last words, for a result without any.
    pub(super) last_text: String,
    /// The `result` line: the summary, or what went wrong.
    pub(super) result: Option<Result<String, String>>,
}

impl Stream {
    /// Read one line; the events it makes for whoever watches.
    pub(super) fn read(&mut self, v: &Value) -> Vec<RunEvent> {
        let mut out = Vec::new();
        match v["event"].as_str() {
            Some("init") => {
                self.conversation = v["conversation_id"].as_str().map(str::to_string);
            }
            Some("step_update") => {
                let s = &v["step_update"];
                match s["step_type"].as_str() {
                    Some("agent_response") => {
                        let step = s["step_index"].as_u64().unwrap_or(0);
                        if step != self.step {
                            self.step = step;
                            self.text.clear();
                        }
                        self.text
                            .push_str(s["text_delta"].as_str().unwrap_or_default());
                        if s["state"] == "DONE" {
                            let text = std::mem::take(&mut self.text).trim().to_string();
                            if !text.is_empty() {
                                self.last_text = text.clone();
                                out.push(RunEvent::Thought(text));
                            }
                        }
                    }
                    Some("tool") if s["state"] == "ERROR" => {
                        let name = s["tool_name"].as_str().unwrap_or("tool");
                        let message = s["tool_info"]["error"]["message"]
                            .as_str()
                            .unwrap_or("refused");
                        if refused_by_agy(name, message) {
                            out.push(RunEvent::Action {
                                text: name.strip_prefix(TOOL_PREFIX).unwrap_or(name).to_string(),
                                ok: false,
                                detail: message.to_string(),
                                thumbnail: None,
                            });
                        }
                    }
                    _ => {}
                }
            }
            Some("result") => {
                let r = &v["result"];
                let u = &r["usage"];
                // As agy 1.5.21 counts them, with Claude and Gemini models
                // alike: the cached tokens are apart from the input (one
                // call read 3506 from the cache with 2331 input), the
                // output counts the thinking, and the total is input and
                // output (Gemini 4 Neon: 15053 = 14854 + 199, of which
                // 143 thinking).
                out.push(RunEvent::Usage {
                    input: u["input_tokens"].as_u64().unwrap_or(0),
                    output: u["output_tokens"].as_u64().unwrap_or(0),
                    cached: u["cache_read_tokens"].as_u64().unwrap_or(0),
                    cost_usd: None,
                });
                if self.conversation.is_none() {
                    self.conversation = r["conversation_id"].as_str().map(str::to_string);
                }
                self.result = Some(if r["status"] == "SUCCESS" {
                    Ok(r["response"]
                        .as_str()
                        .unwrap_or_default()
                        .trim()
                        .to_string())
                } else {
                    Err(error_text(&r["error"])
                        .unwrap_or_else(|| r["status"].as_str().unwrap_or("error").to_lowercase()))
                });
            }
            _ => {}
        }
        out
    }
}

/// A tool call agy refused itself: one of its own tools (the hook), a name
/// that is not a tool, or arguments that do not fit. Helio's server never
/// heard of it, so its events file has no line for it. (Its own errors
/// come back as `ERROR` too, and are in that file.)
fn refused_by_agy(tool: &str, message: &str) -> bool {
    !tool.starts_with(TOOL_PREFIX)
        || message.starts_with("invalid arguments")
        || message.starts_with("unknown tool")
}

/// An error's words, whether a string or an object with a message.
fn error_text(e: &Value) -> Option<String> {
    e.as_str()
        .or_else(|| e["message"].as_str())
        .or_else(|| e["short_error"].as_str())
        .map(str::to_string)
        .filter(|s| !s.trim().is_empty())
}

/// What went wrong, from stderr: the short error on its `AGY_ERROR:` line
/// (a quota, a model it does not know), else its last line.
pub(super) fn stderr_error(stderr: &str) -> String {
    stderr
        .lines()
        .rev()
        .find_map(|l| l.split_once("AGY_ERROR:"))
        .and_then(|(_, json)| serde_json::from_str::<Value>(json.trim()).ok())
        .and_then(|e| error_text(&e))
        .or_else(|| {
            stderr
                .lines()
                .rfind(|l| !l.trim().is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Lines as agy 1.5.21 printed them (a run against the stand-in API,
    /// and a real one's streamed words).
    fn read_all(lines: &[Value]) -> (Stream, Vec<RunEvent>) {
        let mut stream = Stream::default();
        let events = lines.iter().flat_map(|l| stream.read(l)).collect();
        (stream, events)
    }

    #[test]
    fn streamed_words_become_one_thought_and_the_result_the_summary() {
        let step = |state: &str, delta: &str| {
            json!({"event": "step_update", "step_update": {"conversation_id": "c1",
                "step_index": 1, "state": state, "step_type": "agent_response",
                "text_delta": delta}})
        };
        let (stream, events) = read_all(&[
            json!({"event": "init", "conversation_id": "c1", "init": {"agent": "helio"}}),
            step("ACTIVE", "The screen "),
            step("ACTIVE", "shows "),
            step("DONE", "Notepad.\n"),
            json!({"event": "result", "result": {"conversation_id": "c1", "status": "SUCCESS",
                "response": "The screen shows Notepad.\n", "usage": {"input_tokens": 10147,
                "output_tokens": 105, "thinking_tokens": 0, "cache_read_tokens": 8997,
                "total_tokens": 10252}}}),
        ]);
        assert_eq!(stream.conversation.as_deref(), Some("c1"));
        assert!(matches!(&events[0], RunEvent::Thought(t) if t == "The screen shows Notepad."));
        assert!(matches!(
            events[1],
            RunEvent::Usage {
                input: 10147,
                output: 105,
                cached: 8997,
                ..
            }
        ));
        assert_eq!(
            stream.result,
            Some(Ok("The screen shows Notepad.".to_string()))
        );
    }

    #[test]
    fn only_calls_agy_refused_itself_are_logged() {
        let error = |tool: &str, message: &str| {
            json!({"event": "step_update", "step_update": {"step_index": 2, "state": "ERROR",
                "step_type": "tool", "tool_name": tool, "tool_info": {"name": tool,
                "error": {"type": "TOOL_ERROR", "message": message}}}})
        };
        let (_, events) = read_all(&[
            error("list_resources", "tool call denied by pre-tool hook"),
            error(
                "mcp_helio_run_screenshot",
                "invalid arguments:\n- missing property 'toolSummary'",
            ),
            error(
                "mcp_helio_run_nonexistent",
                "unknown tool: \"mcp_helio_run_nonexistent\"",
            ),
            // Helio's own answer: its events file has it.
            error(
                "mcp_helio_run_screenshot",
                "Name a host to connect to: none is paired.",
            ),
        ]);
        let refused: Vec<&str> = events
            .iter()
            .map(|e| match e {
                RunEvent::Action {
                    text, ok: false, ..
                } => text.as_str(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(refused, ["list_resources", "screenshot", "nonexistent"]);
    }

    #[test]
    fn a_failed_run_says_why() {
        let (stream, _) = read_all(&[json!({"event": "result", "result": {"status": "ERROR",
            "error": "RESOURCE_EXHAUSTED (code 429): Individual quota reached."}})]);
        assert_eq!(
            stream.result,
            Some(Err(
                "RESOURCE_EXHAUSTED (code 429): Individual quota reached.".to_string()
            ))
        );
        let stderr = "error: Individual quota reached.\nAGY_ERROR: {\"short_error\":\
            \"RESOURCE_EXHAUSTED (code 429): Individual quota reached.\",\"status\":\
            \"RESOURCE_EXHAUSTED\"}\n";
        assert_eq!(
            stderr_error(stderr),
            "RESOURCE_EXHAUSTED (code 429): Individual quota reached."
        );
        assert_eq!(stderr_error("plain trouble\n\n"), "plain trouble");
    }
}
