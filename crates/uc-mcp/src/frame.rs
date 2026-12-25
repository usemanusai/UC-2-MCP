//! Frame-aware script evaluation.
//!
//! `uc-browser` resolves selectors across every frame, but its frame evaluator
//! is private. The MCP tools need the same primitive to describe an element in
//! the frame it lives in and to interact with same-origin iframes.

use serde_json::{json, Value};
use uc_browser::locators::{frame_tree, FramePath, Located};
use uc_browser::CdpSession;

/// Evaluate `script` in `frame`, or in the main document when it is `None`.
pub async fn evaluate_in_frame(
    session: &mut CdpSession,
    frame: Option<&FramePath>,
    script: &str,
) -> Result<Value, String> {
    let Some(frame) = frame else {
        return session
            .evaluate(script, false)
            .await
            .map_err(|error| error.to_string());
    };
    let world = session
        .call(
            "Page.createIsolatedWorld",
            json!({"frameId": frame.frame_id, "worldName": "uc-mcp"}),
        )
        .await
        .map_err(|error| error.to_string())?;
    let context_id = world
        .get("executionContextId")
        .and_then(Value::as_i64)
        .ok_or_else(|| "Page.createIsolatedWorld returned no context".to_string())?;
    let response = session
        .call(
            "Runtime.evaluate",
            json!({
                "expression": script,
                "contextId": context_id,
                "returnByValue": true,
                "awaitPromise": true,
            }),
        )
        .await
        .map_err(|error| error.to_string())?;
    if response.get("exceptionDetails").is_some() {
        return Err("evaluation threw in frame".to_string());
    }
    Ok(response
        .get("result")
        .and_then(|result| result.get("value"))
        .cloned()
        .unwrap_or(Value::Null))
}

/// Find a selector in the main document or any subframe.
///
/// `uc-browser`'s own `find_in_frames` passes a `return` statement to
/// `Runtime.evaluate` for subframes, which is a syntax error there, so the
/// frame search is repeated here with an expression.
pub async fn find_in_any_frame(session: &mut CdpSession, selector: &str) -> Option<Located> {
    if selector.is_empty() {
        return None;
    }
    let encoded = serde_json::to_string(selector).ok()?;
    let script = format!("document.querySelector({encoded}) !== null");
    let frames = frame_tree(session).await;
    let mut candidates: Vec<Option<FramePath>> = vec![None];
    candidates.extend(
        frames
            .into_iter()
            .filter(|frame| !frame.indexes.is_empty())
            .map(Some),
    );
    for frame in candidates {
        let exists = evaluate_in_frame(session, frame.as_ref(), &script)
            .await
            .unwrap_or(Value::Bool(false));
        if exists == Value::Bool(true) {
            return Some(Located {
                frame,
                selector: selector.to_string(),
            });
        }
    }
    None
}
