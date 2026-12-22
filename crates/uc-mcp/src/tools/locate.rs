//! Element location tools: the three-tier locator and the accessibility tree.
//!
//! Tier 1 resolves an explicit CSS selector across every frame. Tier 2 walks the
//! 510-selector heuristic corpus in `uc-kernel`. Tier 3 extracts the DOM and
//! scores candidate selectors by attribute stability, which is the deterministic
//! stand-in for an LLM tree search. All three reuse `uc-browser`'s frame-aware
//! resolver, so a match always carries the frame it lives in.

use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use uc_browser::discoverer::{best_selector, extract_dom, heuristic_score};
use uc_browser::finder::find_field;
use uc_browser::locators::{safe_find, verify_render_time, Located};
use uc_kernel::heuristics::{corpus_counts, FieldKind};

use crate::error::{ToolResult, UcMcpError};
use crate::state::ServerState;
use crate::tools::browser::note_call;

/// Default per-tier resolution deadline.
const DEFAULT_LOCATE_TIMEOUT_SECS: u64 = 10;

/// Element categories the locator understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ElementType {
    /// Text, email, or password input.
    InputField,
    /// Button that submits or advances the flow.
    ActionButton,
    /// Link that navigates within the application.
    NavigationLink,
    /// Anything else; resolved by the DOM tree search only.
    CustomElement,
}

impl ElementType {
    /// Parse the wire name.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "input_field" => Some(ElementType::InputField),
            "action_button" => Some(ElementType::ActionButton),
            "navigation_link" => Some(ElementType::NavigationLink),
            "custom_element" => Some(ElementType::CustomElement),
            _ => None,
        }
    }

    /// Wire name used in results and logs.
    pub fn as_str(&self) -> &'static str {
        match self {
            ElementType::InputField => "input_field",
            ElementType::ActionButton => "action_button",
            ElementType::NavigationLink => "navigation_link",
            ElementType::CustomElement => "custom_element",
        }
    }
}

/// Arguments for `mcp_uc_locate_element`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct LocateElementArgs {
    /// Session to search; defaults to the most recent session.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Target element type.
    #[schemars(extend("enum" = [
        "input_field",
        "action_button",
        "navigation_link",
        "custom_element"
    ]))]
    pub element_type: String,
    /// Tier 1 explicit CSS selector.
    #[serde(default)]
    pub explicit_selector: Option<String>,
    /// Nested iframe hierarchy the caller expects the element in.
    #[serde(default)]
    pub frame_path: Vec<String>,
    /// Heuristic corpus role for Tier 2 (`email`, `password`, `submit`, `next`).
    #[serde(default)]
    pub field: Option<String>,
    /// Seconds each tier may spend resolving.
    #[serde(default = "default_locate_timeout")]
    pub timeout_secs: u64,
    /// Reject elements that fail the honeypot render check.
    #[serde(default = "default_true")]
    pub verify_render: bool,
}

fn default_locate_timeout() -> u64 {
    DEFAULT_LOCATE_TIMEOUT_SECS
}

fn default_true() -> bool {
    true
}

/// Arguments for `mcp_uc_extract_accessibility_tree`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct AccessibilityTreeArgs {
    /// Session to inspect; defaults to the most recent session.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Only include nodes at or below this depth.
    #[serde(default = "default_max_depth")]
    pub max_depth: u32,
    /// Include nodes Chrome marks as ignored.
    #[serde(default)]
    pub include_ignored: bool,
    /// Cap on returned nodes.
    #[serde(default = "default_max_nodes")]
    pub max_nodes: usize,
}

fn default_max_depth() -> u32 {
    12
}

fn default_max_nodes() -> usize {
    2000
}

/// Map the tool's element type onto a heuristic corpus role.
fn field_for(element_type: ElementType, explicit: Option<&str>) -> Option<FieldKind> {
    if let Some(field) = explicit {
        return FieldKind::parse(field);
    }
    match element_type {
        ElementType::InputField => Some(FieldKind::Email),
        ElementType::ActionButton => Some(FieldKind::Submit),
        ElementType::NavigationLink => Some(FieldKind::Next),
        ElementType::CustomElement => None,
    }
}

/// Describe a resolved element.
async fn describe(
    session: &mut uc_browser::CdpSession,
    located: &Located,
    verify_render: bool,
) -> Value {
    let selector = serde_json::to_string(&located.selector).unwrap_or_else(|_| "\"\"".to_string());
    let script = format!(
        "(() => {{ const el = document.querySelector({selector}); \
         if (!el) return null; \
         const rect = el.getBoundingClientRect(); \
         const style = window.getComputedStyle(el); \
         return {{ \
           tag: el.tagName || '', \
           text: (el.innerText || el.textContent || '').slice(0, 300), \
           displayed: !!(el.offsetWidth || el.offsetHeight || rect.width || rect.height) \
             && style.visibility !== 'hidden' && style.display !== 'none', \
           enabled: !el.disabled, \
           type: el.type || '', \
           name: el.name || '', \
           id: el.id || '', \
           rect: {{ x: rect.x, y: rect.y, width: rect.width, height: rect.height }} \
         }}; }})()"
    );
    let element = session.evaluate(&script, false).await.ok();

    let verdict = if verify_render {
        let verdict = verify_render_time(session, located, "element").await;
        Some(json!({"valid": verdict.valid, "risk": verdict.risk}))
    } else {
        None
    };

    json!({
        "selector": located.selector,
        "frame": located.frame.as_ref().map(|frame| json!({
            "indexes": frame.indexes,
            "frame_id": frame.frame_id,
        })),
        "element": element,
        "render_verdict": verdict,
    })
}

/// Resolve an element through the three tiers.
pub async fn locate_element(state: &ServerState, args: LocateElementArgs) -> ToolResult<Value> {
    let element_type = ElementType::parse(&args.element_type).ok_or_else(|| {
        UcMcpError::InvalidArgument(format!(
            "element_type must be input_field, action_button, navigation_link, or custom_element (got '{}')",
            args.element_type
        ))
    })?;
    let element_type_name = element_type.as_str();

    let handle = state.sessions.resolve(args.session_id.as_deref()).await?;
    let mut session = handle.lock().await;
    note_call(&mut session);

    let timeout = Duration::from_secs(args.timeout_secs.max(1));
    let mut attempts: Vec<Value> = Vec::new();

    // Tier 1: explicit selector.
    if let Some(selector) = args
        .explicit_selector
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        match safe_find(&mut session.cdp, selector, timeout, element_type_name).await {
            Ok(located) => {
                let detail = describe(&mut session.cdp, &located, args.verify_render).await;
                return Ok(json!({
                    "session_id": session.id,
                    "tier": 1,
                    "tier_name": "explicit_selector",
                    "resolved": true,
                    "element_type": element_type_name,
                    "requested_frame_path": args.frame_path,
                    "detail": detail,
                    "attempts": attempts,
                }));
            }
            Err(error) => attempts.push(json!({
                "tier": 1,
                "tier_name": "explicit_selector",
                "selector": selector,
                "error": error.to_string(),
            })),
        }
    }

    // Tier 2: heuristic corpus.
    if let Some(field) = field_for(element_type, args.field.as_deref()) {
        match find_field(&mut session.cdp, field).await {
            Ok(Some(candidate)) => {
                let located = Located::main(candidate.selector.clone());
                let detail = describe(&mut session.cdp, &located, args.verify_render).await;
                return Ok(json!({
                    "session_id": session.id,
                    "tier": 2,
                    "tier_name": "heuristic_corpus",
                    "resolved": true,
                    "element_type": element_type_name,
                    "field": field.key(),
                    "corpus": corpus_counts(),
                    "requested_frame_path": args.frame_path,
                    "detail": detail,
                    "attempts": attempts,
                }));
            }
            Ok(None) => attempts.push(json!({
                "tier": 2,
                "tier_name": "heuristic_corpus",
                "field": field.key(),
                "error": "no selector in the corpus matched",
            })),
            Err(error) => attempts.push(json!({
                "tier": 2,
                "tier_name": "heuristic_corpus",
                "field": field.key(),
                "error": error.to_string(),
            })),
        }
    }

    // Tier 3: DOM extraction plus attribute-stability scoring.
    let elements = extract_dom(&mut session.cdp).await;
    let scored = heuristic_score(&elements);
    let candidates: Vec<(String, u32)> = elements.iter().filter_map(best_selector).collect();

    let mut resolved: Option<(String, u32)> = None;
    for (selector, rank) in &candidates {
        if safe_find(
            &mut session.cdp,
            selector,
            Duration::from_secs(2),
            element_type_name,
        )
        .await
        .is_ok()
        {
            resolved = Some((selector.clone(), *rank));
            break;
        }
    }

    match resolved {
        Some((selector, rank)) => {
            let located = Located::main(selector.clone());
            let detail = describe(&mut session.cdp, &located, args.verify_render).await;
            Ok(json!({
                "session_id": session.id,
                "tier": 3,
                "tier_name": "dom_tree_search",
                "resolved": true,
                "element_type": element_type_name,
                "stability_rank": rank,
                "dom_elements_examined": elements.len(),
                "candidates_considered": candidates.len(),
                "scored_selectors": {
                    "username": scored.username,
                    "password": scored.password,
                    "submit": scored.submit,
                },
                "requested_frame_path": args.frame_path,
                "detail": detail,
                "attempts": attempts,
            }))
        }
        None => Ok(json!({
            "session_id": session.id,
            "tier": 3,
            "tier_name": "dom_tree_search",
            "resolved": false,
            "element_type": element_type_name,
            "dom_elements_examined": elements.len(),
            "candidates_considered": candidates.len(),
            "requested_frame_path": args.frame_path,
            "attempts": attempts,
        })),
    }
}

/// Return the page's accessibility tree.
pub async fn extract_accessibility_tree(
    state: &ServerState,
    args: AccessibilityTreeArgs,
) -> ToolResult<Value> {
    let handle = state.sessions.resolve(args.session_id.as_deref()).await?;
    let mut session = handle.lock().await;
    note_call(&mut session);

    session
        .cdp
        .call("Accessibility.enable", json!({}))
        .await
        .map_err(|error| {
            UcMcpError::Browser(uc_browser::BrowserError::DevTools(error.to_string()))
        })?;

    let tree = session
        .cdp
        .call("Accessibility.getFullAXTree", json!({}))
        .await
        .map_err(|error| {
            UcMcpError::Browser(uc_browser::BrowserError::DevTools(error.to_string()))
        })?;

    let nodes = tree
        .get("nodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut flattened = Vec::new();
    for node in &nodes {
        if flattened.len() >= args.max_nodes {
            break;
        }
        let ignored = node
            .get("ignored")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if ignored && !args.include_ignored {
            continue;
        }
        let depth = node
            .get("depth")
            .and_then(Value::as_u64)
            .unwrap_or_default() as u32;
        if depth > args.max_depth {
            continue;
        }
        flattened.push(json!({
            "node_id": node.get("nodeId"),
            "parent_id": node.get("parentId"),
            "role": node.get("role").and_then(|role| role.get("value")),
            "name": node.get("name").and_then(|name| name.get("value")),
            "value": node.get("value").and_then(|value| value.get("value")),
            "description": node.get("description").and_then(|value| value.get("value")),
            "ignored": ignored,
            "child_ids": node.get("childIds"),
        }));
    }

    Ok(json!({
        "session_id": session.id,
        "url": session.cdp.current_url().await.unwrap_or_default(),
        "total_nodes": nodes.len(),
        "returned_nodes": flattened.len(),
        "max_depth": args.max_depth,
        "nodes": flattened,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_types_map_onto_corpus_roles() {
        assert_eq!(
            field_for(ElementType::InputField, None),
            Some(FieldKind::Email)
        );
        assert_eq!(
            field_for(ElementType::ActionButton, None),
            Some(FieldKind::Submit)
        );
        assert_eq!(
            field_for(ElementType::NavigationLink, None),
            Some(FieldKind::Next)
        );
        assert_eq!(field_for(ElementType::CustomElement, None), None);
    }

    #[test]
    fn an_explicit_field_overrides_the_element_type() {
        assert_eq!(
            field_for(ElementType::InputField, Some("password")),
            Some(FieldKind::Password)
        );
        assert_eq!(field_for(ElementType::InputField, Some("nonsense")), None);
    }

    #[test]
    fn element_types_parse_from_the_wire_name() {
        assert_eq!(
            ElementType::parse("input_field"),
            Some(ElementType::InputField)
        );
        assert_eq!(
            ElementType::parse(" ACTION_BUTTON "),
            Some(ElementType::ActionButton)
        );
        assert_eq!(ElementType::parse("hover"), None);
    }

    #[test]
    fn element_type_wire_names_match_the_schema() {
        assert_eq!(ElementType::InputField.as_str(), "input_field");
        assert_eq!(ElementType::ActionButton.as_str(), "action_button");
        assert_eq!(ElementType::NavigationLink.as_str(), "navigation_link");
        assert_eq!(ElementType::CustomElement.as_str(), "custom_element");
    }
}
