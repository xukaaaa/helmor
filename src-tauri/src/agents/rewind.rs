//! Rewind an agent session to a prior user message. Claude-only — the
//! sidecar's `rewind` method drives `forkSession` (conversation) and
//! `Query.rewindFiles` (files); this module is the Rust orchestration: load
//! the session's provider id + workspace cwd, resolve the Claude transcript
//! uuids the SDK APIs expect (Helmor's own `user_prompt` rows carry no SDK
//! uuid), abort any in-flight stream, round-trip the sidecar RPC, swap
//! `provider_session_id` when the conversation forked, and broadcast
//! `SessionRewound` so every frontend refetches the thread + session list.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tauri::{AppHandle, Runtime};
use uuid::Uuid;

use crate::models::{self, db};
use crate::platform::paths::home_dir;
use crate::sidecar::{ManagedSidecar, SidecarRequest};
use crate::ui_sync::{publish, UiMutationEvent};
use crate::workspace::helpers::workspace_path;

/// Slightly longer than the sidecar's own 60 s rewind cap so a slow fork
/// surfaces as a sidecar-side error rather than a Rust-side timeout.
const REWIND_TIMEOUT: Duration = Duration::from_secs(65);

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindAgentRequest {
    pub session_id: String,
    pub message_id: String,
    /// "conversation" | "files" | "both" — validated sidecar-side.
    pub mode: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindAgentResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_changed: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub insertions: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deletions: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// Load `(provider_session_id, workspace_id)` for a session in a single read.
fn load_session_context(session_id: &str) -> Result<(Option<String>, String)> {
    let conn = db::read_conn()?;
    let (provider_session_id, workspace_id): (Option<String>, Option<String>) = conn
        .query_row(
            "SELECT provider_session_id, workspace_id FROM sessions WHERE id = ?1",
            [session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .context("Failed to read session row for rewind")?;
    let workspace_id =
        workspace_id.ok_or_else(|| anyhow::anyhow!("session {session_id} has no workspace_id"))?;
    Ok((provider_session_id, workspace_id))
}

/// Resolve the workspace's working directory — the sidecar needs it so the
/// transient resumed `Query` spawns the CLI in the project the session lives
/// under (`~/.claude/projects/<cwd>`). `forkSession` can search all dirs, but
/// `rewindFiles`'s resumed query is cwd-scoped.
fn resolve_cwd(workspace_id: &str) -> Result<String> {
    let record = models::workspaces::load_workspace_record_by_id(workspace_id)?
        .ok_or_else(|| anyhow::anyhow!("workspace {workspace_id} not found"))?;
    workspace_path(&record)
        .map(|p| p.display().to_string())
        .context("Failed to resolve workspace path for rewind")
}

/// Best-effort abort of an in-flight stream before rewinding. The sidecar's
/// `rewind` assumes the session is idle; a stopSession lets any running turn
/// finalize first. Errors are logged, not fatal — the rewind can still
/// proceed against a just-stopped session.
fn abort_in_flight_stream(sidecar: &ManagedSidecar, session_id: &str) {
    let stop = SidecarRequest {
        id: Uuid::new_v4().to_string(),
        method: "stopSession".to_string(),
        params: serde_json::json!({ "sessionId": session_id, "provider": "claude" }),
    };
    if let Err(error) = sidecar.send(&stop) {
        tracing::warn!(session_id = %session_id, "stopSession before rewind failed: {error}");
    }
}

// --- Claude transcript uuid resolution -------------------------------------

/// The two Claude transcript uuids a rewind needs, resolved from the session
/// transcript file. Helmor's `user_prompt` rows carry no SDK uuid (the SDK
/// never streams the prompt back as a `user` event), so we read the
/// transcript (`~/.claude/projects/<so(cwd)>/<provider_session_id>.jsonl`) —
/// the same source `forkSession`/`rewindFiles` match against.
///
/// - `user_uuid`: the target user-prompt message's transcript uuid (for
///   `rewindFiles`).
/// - `fork_uuid`: the PREVIOUS turn's final assistant message transcript uuid
///   (for `forkSession`, re-send semantics). `None` for the first turn —
///   nothing to fork back to.
struct RewindTarget {
    user_uuid: Option<String>,
    fork_uuid: Option<String>,
    /// `session_messages.rowid` of the target user-prompt row. Used to
    /// truncate Helmor's own message store after a fork (the fork drops the
    /// target prompt + everything after; Helmor's rows are otherwise
    /// independent of the Claude transcript).
    target_rowid: i64,
}

/// Resolve the rewind target by mapping the Nth Helmor `user_prompt` row to
/// the Nth prompt-user transcript entry (1:1: every turn pushes exactly one
/// prompt-user entry; sidechains filtered to match the SDK's own fork filter).
fn resolve_rewind_target(
    session_id: &str,
    message_id: &str,
    provider_session_id: &str,
    cwd: &str,
) -> Result<RewindTarget> {
    let conn = db::read_conn()?;

    // The target must be a `user_prompt` row (the only user rows that render
    // as standalone user bubbles; `type=user` tool_results fold into the
    // preceding assistant turn). Confirm + compute its 0-based index among the
    // session's `user_prompt` rows by rowid order.
    let target_type: Option<String> = conn
        .query_row(
            "SELECT json_extract(content, '$.type') FROM session_messages WHERE id = ?1",
            [message_id],
            |row| row.get(0),
        )
        .ok()
        .flatten();
    if target_type.as_deref() != Some("user_prompt") {
        return Err(anyhow::anyhow!(
            "rewind target {message_id} is not a user_prompt (got {target_type:?})"
        ));
    }
    let (index, target_rowid): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), (SELECT rowid FROM session_messages WHERE id = ?2) \
		 FROM session_messages \
		 WHERE session_id = ?1 AND json_extract(content, '$.type') = 'user_prompt' \
		 AND rowid < (SELECT rowid FROM session_messages WHERE id = ?2)",
        rusqlite::params![session_id, message_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if index < 0 || target_rowid <= 0 {
        return Err(anyhow::anyhow!("rewind target {message_id} not found"));
    }

    let anchors = read_turn_anchors(&transcript_path(cwd, provider_session_id)?)?;
    let pair = anchors.get(index as usize).cloned();
    let Some((user_uuid, fork_uuid)) = pair else {
        return Err(anyhow::anyhow!(
            "rewind target index {index} out of range (transcript has {} prompt entries)",
            anchors.len()
        ));
    };
    Ok(RewindTarget {
        user_uuid: Some(user_uuid),
        fork_uuid,
        target_rowid,
    })
}

/// Ordered `(prompt_user_uuid, preceding_assistant_uuid)` pairs from the
/// transcript. `preceding_assistant_uuid` is the last assistant entry before
/// the prompt (the previous turn's final assistant block) — `None` for the
/// first turn. Mirrors `forkSession`'s `wR` filter (`!isSidechain`) so the
/// indices line up with what the SDK forks.
fn read_turn_anchors(path: &PathBuf) -> Result<Vec<(String, Option<String>)>> {
    let file = File::open(path)
        .with_context(|| format!("Failed to open Claude transcript {}", path.display()))?;
    let reader = BufReader::new(file);
    let mut anchors: Vec<(String, Option<String>)> = Vec::new();
    let mut last_assistant_uuid: Option<String> = None;
    for line in reader.lines() {
        let line = line.context("Failed to read Claude transcript line")?;
        if line.trim().is_empty() {
            continue;
        }
        let v: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if v.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let ty = v.get("type").and_then(Value::as_str).unwrap_or("");
        let uuid = v.get("uuid").and_then(Value::as_str).map(String::from);
        if ty == "user" && is_prompt_user(&v) {
            if let Some(u) = uuid {
                anchors.push((u, last_assistant_uuid.clone()));
            }
        } else if ty == "assistant" {
            if let Some(u) = uuid {
                last_assistant_uuid = Some(u);
            }
        }
    }
    Ok(anchors)
}

/// A transcript user entry is a "prompt" (vs a tool_result wrapper) when its
/// `message.content` is a bare string or an array with no `tool_result` block.
fn is_prompt_user(v: &Value) -> bool {
    let Some(content) = v.get("message").and_then(|m| m.get("content")) else {
        return false;
    };
    match content {
        Value::String(_) => true,
        Value::Array(arr) => !arr
            .iter()
            .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_result")),
        _ => false,
    }
}

/// `~/.claude/projects/<so(cwd)>/<provider_session_id>.jsonl` — honoring the
/// `CLAUDE_CONFIG_DIR` override exactly like the SDK's `Vt()`.
fn transcript_path(cwd: &str, provider_session_id: &str) -> Result<PathBuf> {
    let config_dir = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => home_dir()
            .context("Could not resolve home dir for Claude transcript path")?
            .join(".claude"),
    };
    Ok(config_dir
        .join("projects")
        .join(so_hash(cwd))
        .join(format!("{provider_session_id}.jsonl")))
}

/// Reproduce the SDK's `So(cwd)`: replace every non-alphanumeric char with
/// `-`; if the result exceeds 200 chars, truncate to 200 and append `-<base36
/// of abs(hash(cwd))>` where the hash is the classic Java string hash
/// (`Ny`: `t = (t<<5)-t + char | 0`).
fn so_hash(cwd: &str) -> String {
    let normalized: String = cwd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let len = normalized.chars().count();
    if len <= 200 {
        return normalized;
    }
    let prefix: String = normalized.chars().take(200).collect();
    let abs = (ny_hash(cwd) as i64).unsigned_abs();
    format!("{prefix}-{}", radix36(abs))
}

/// Java-style 32-bit string hash over UTF-16 code units (matches JS
/// `charCodeAt`).
fn ny_hash(s: &str) -> i32 {
    let mut t: i32 = 0;
    for u in s.encode_utf16() {
        t = t.wrapping_shl(5).wrapping_sub(t).wrapping_add(u as i32);
    }
    t
}

/// `Number.prototype.toString(36)` for a non-negative integer.
fn radix36(mut n: u64) -> String {
    if n == 0 {
        return "0".into();
    }
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out: Vec<u8> = Vec::new();
    while n > 0 {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_else(|_| "0".into())
}

pub fn rewind_agent<R: Runtime>(
    sidecar: &ManagedSidecar,
    app: &AppHandle<R>,
    request: RewindAgentRequest,
) -> Result<RewindAgentResult> {
    let (stored_provider_session_id, workspace_id) = load_session_context(&request.session_id)?;
    let provider_session_id = stored_provider_session_id.ok_or_else(|| {
        anyhow::anyhow!(
            "session {} has no provider_session_id to rewind",
            request.session_id
        )
    })?;
    let cwd = resolve_cwd(&workspace_id)?;

    abort_in_flight_stream(sidecar, &request.session_id);

    let target = resolve_rewind_target(
        &request.session_id,
        &request.message_id,
        &provider_session_id,
        &cwd,
    )
    .context("Failed to resolve Claude rewind target uuids")?;

    let mode = request.mode.as_str();
    let wants_files = mode == "files" || mode == "both";
    let wants_conversation = mode == "conversation" || mode == "both";

    // `rewindFiles` wants the target user-prompt transcript uuid. None only if
    // the transcript had no prompt entry for this index (shouldn't happen).
    let user_message_id = target.user_uuid.clone().unwrap_or_default();

    // `forkSession` wants the PREVIOUS turn's assistant uuid. None = first
    // turn: there's nothing to fork back to, so conversation rewind uses
    // fresh-session semantics — drop the first prompt + its response, clear
    // `provider_session_id` so the next send starts a new Claude session
    // (the frontend restores the prompt to the composer). For `both`, files
    // still run first on the current session (on a fork they soft-skip — the
    // fork carries no file-history snapshots).
    let fork_uuid = target.fork_uuid.clone();
    let first_turn = wants_conversation && fork_uuid.is_none();
    // Effective mode sent to the sidecar. `""` = no sidecar call (pure
    // conversation first-turn — fresh-session is handled locally).
    let effective_mode: &str = if first_turn {
        if wants_files {
            "files"
        } else {
            ""
        }
    } else {
        mode
    };

    let mut new_session_id: Option<String> = None;
    let mut files_changed: Option<Vec<String>> = None;
    let mut insertions: Option<i64> = None;
    let mut deletions: Option<i64> = None;
    let mut result_warning: Option<String> = None;
    let mut error: Option<String> = None;

    // Pure conversation first-turn has no sidecar work — fresh-session is
    // handled entirely locally (no fork, no files). Every other path round-trips
    // the sidecar (files-only, or conversation fork, or both).
    if !effective_mode.is_empty() {
        let request_id = Uuid::new_v4().to_string();
        let mut params = Map::new();
        params.insert(
            "providerSessionId".into(),
            Value::String(provider_session_id.clone()),
        );
        params.insert(
            "userMessageId".into(),
            Value::String(user_message_id.clone()),
        );
        params.insert(
            "forkUpToMessageId".into(),
            Value::String(fork_uuid.clone().unwrap_or_default()),
        );
        params.insert("mode".into(), Value::String(effective_mode.to_string()));
        params.insert("cwd".into(), Value::String(cwd));
        if let Some(proxy) = crate::agents::streaming::load_agent_proxy_setting() {
            params.insert("agentProxy".into(), proxy);
        }

        let sidecar_req = SidecarRequest {
            id: request_id.clone(),
            method: "rewindAgent".to_string(),
            params: Value::Object(params),
        };

        let rx = sidecar.subscribe(&request_id);
        if let Err(err) = sidecar.send(&sidecar_req) {
            sidecar.unsubscribe(&request_id);
            return Err(anyhow::anyhow!("rewind sidecar send failed: {err}"));
        }

        loop {
            match rx.recv_timeout(REWIND_TIMEOUT) {
                Ok(event) => match event.event_type() {
                    "rewindResult" => {
                        new_session_id = event
                            .raw
                            .get("newSessionId")
                            .and_then(Value::as_str)
                            .map(String::from)
                            .filter(|s| !s.is_empty());
                        files_changed = event
                            .raw
                            .get("filesChanged")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(String::from)
                                    .collect()
                            });
                        insertions = event.raw.get("insertions").and_then(Value::as_i64);
                        deletions = event.raw.get("deletions").and_then(Value::as_i64);
                        if let Some(w) = event
                            .raw
                            .get("warning")
                            .and_then(Value::as_str)
                            .map(String::from)
                            .filter(|s| !s.is_empty())
                        {
                            result_warning = Some(w);
                        }
                        break;
                    }
                    "error" => {
                        error = Some(
                            event
                                .raw
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("rewind failed")
                                .to_string(),
                        );
                        break;
                    }
                    _ => {}
                },
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    error = Some(format!(
                        "rewind timed out after {}s",
                        REWIND_TIMEOUT.as_secs()
                    ));
                    break;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    error = Some("sidecar disconnected during rewind".to_string());
                    break;
                }
            }
        }

        sidecar.unsubscribe(&request_id);

        if let Some(message) = error {
            return Err(anyhow::anyhow!(message));
        }
    }

    // Mirror the conversation rewind in Helmor's own message store. Helmor's
    // `session_messages` rows are independent of the Claude transcript, so
    // without this the thread would still show the dropped messages.
    //
    // - Fork (not first turn): swap `provider_session_id` to the forked
    //   session + truncate from the target prompt row (drop it + everything
    //   after; the frontend restores the prompt text to the composer).
    // - Fresh session (first turn): clear `provider_session_id` so the next
    //   send starts a new Claude session + truncate from the target row.
    if first_turn {
        models::sessions::clear_provider_session_id(&request.session_id)
            .context("Failed to clear provider_session_id for fresh-session rewind")?;
        models::sessions::truncate_session_messages_from(&request.session_id, target.target_rowid)
            .context("Failed to truncate session messages after fresh-session rewind")?;
    } else if let Some(new_id) = new_session_id.as_deref() {
        models::sessions::set_provider_session_id(&request.session_id, new_id)
            .context("Failed to swap provider_session_id after rewind")?;
        models::sessions::truncate_session_messages_from(&request.session_id, target.target_rowid)
            .context("Failed to truncate session messages after rewind fork")?;
    }

    publish(
        app,
        UiMutationEvent::SessionRewound {
            session_id: request.session_id.clone(),
            workspace_id,
        },
    );

    Ok(RewindAgentResult {
        new_session_id,
        files_changed,
        insertions,
        deletions,
        warning: result_warning,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `so_hash` must reproduce the SDK's `So(cwd)` exactly — it's the
    /// directory name the CLI writes the transcript under, so a mismatch
    /// means we'd never find the file. Ground truth generated from the
    /// SDK's own `So`/`Ny`/`R6` (sdk.mjs).
    #[test]
    fn so_hash_matches_sdk() {
        assert_eq!(
            so_hash("/Users/ducbui/helmor-dev/workspaces/CLIProxyAPIPlus/aquarius"),
            "-Users-ducbui-helmor-dev-workspaces-CLIProxyAPIPlus-aquarius"
        );
        assert_eq!(
            so_hash("/Users/ducbui/helmor/workspaces/helmor/dustyhands"),
            "-Users-ducbui-helmor-workspaces-helmor-dustyhands"
        );
        assert_eq!(so_hash("hello"), "hello");
        assert_eq!(so_hash("a.b_c d"), "a-b-c-d");
    }

    /// Long cwd (>200 chars) truncates + appends `-<base36 abs hash>`.
    #[test]
    fn so_hash_truncates_long_cwd() {
        let cwd = "x".repeat(250);
        let got = so_hash(&cwd);
        assert_eq!(got.len(), 200 + "-mmfaww".len());
        assert!(got.starts_with(&"x".repeat(200)));
        assert_eq!(got, format!("{}-mmfaww", "x".repeat(200)));
    }

    #[test]
    fn is_prompt_user_detects_tool_results() {
        // Bare-string content = a real prompt.
        let prompt = serde_json::json!({
            "type": "user", "uuid": "u1",
            "message": { "role": "user", "content": "hello world" }
        });
        assert!(is_prompt_user(&prompt));

        // Array with a tool_result block = a tool_result wrapper, not a prompt.
        let tool_result = serde_json::json!({
            "type": "user", "uuid": "u2",
            "message": { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "t1", "content": "ok" }
            ]}
        });
        assert!(!is_prompt_user(&tool_result));

        // Array with only text/image blocks = a prompt (e.g. prompt + image).
        let prompt_with_image = serde_json::json!({
            "type": "user", "uuid": "u3",
            "message": { "role": "user", "content": [
                { "type": "text", "text": "see this" },
                { "type": "image", "source": { "type": "base64" } }
            ]}
        });
        assert!(is_prompt_user(&prompt_with_image));
    }

    /// `read_turn_anchors` builds `(prompt_uuid, preceding_assistant_uuid)`
    /// pairs in transcript order, skipping sidechains + tool_result users.
    #[test]
    fn read_turn_anchors_orders_and_skips() {
        let dir = tempfile::tempdir().unwrap();
        let transcript = dir.path().join("sess.jsonl");
        std::fs::write(
			&transcript,
			// Sidechain prompt (skipped), real prompt (turn 0, no prev asst),
			// two assistant blocks (turn 0 response), tool_result user (skipped),
			// a third assistant block (still turn 0), real prompt (turn 1,
			// prev asst = last block of turn 0).
			concat!(
				r#"{"type":"user","uuid":"side-u","isSidechain":true,"message":{"role":"user","content":"x"}}"#, "\n",
				r#"{"type":"user","uuid":"p0","message":{"role":"user","content":"first prompt"}}"#, "\n",
				r#"{"type":"assistant","uuid":"a0a","message":{"role":"assistant","content":"a0a"}}"#, "\n",
				r#"{"type":"assistant","uuid":"a0b","message":{"role":"assistant","content":"a0b"}}"#, "\n",
				r#"{"type":"user","uuid":"tr0","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t","content":"ok"}]}}"#, "\n",
				r#"{"type":"assistant","uuid":"a0c","message":{"role":"assistant","content":"a0c"}}"#, "\n",
				r#"{"type":"user","uuid":"p1","message":{"role":"user","content":"second prompt"}}"#, "\n",
			),
		)
		.unwrap();
        let anchors = read_turn_anchors(&transcript).unwrap();
        assert_eq!(
            anchors,
            vec![
                ("p0".to_string(), None),
                ("p1".to_string(), Some("a0c".to_string())),
            ]
        );
    }
}
