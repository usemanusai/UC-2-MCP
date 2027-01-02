//! Element location tools: the four-tier locator and the accessibility tree.
//!
//! Tier 1 resolves an explicit CSS selector across every frame. Tier 2 walks the
//! 9,936-selector heuristic corpus in `uc-kernel`. Tier 3 extracts the DOM and
//! scores candidate selectors by attribute stability, which is the deterministic
//! stand-in for an LLM tree search. Tier 4 asks the REA extension for its live
//! selector map, which is what the page contains right now rather than what a
//! static corpus or a post-hoc DOM snapshot can name. All four reuse
//! `uc-browser`'s frame-aware resolver, so a match always carries the frame it
//! lives in.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use uc_browser::discoverer::{best_selector, extract_dom, heuristic_score};
use uc_browser::finder::find_field;
use uc_browser::locators::{frame_tree, safe_find, verify_render_time, Located};
use uc_browser::rea_bridge::{live_selectors, ReaFieldRole, ReaSelectorRecord};
use uc_kernel::heuristics::{corpus_counts, FieldKind};

use crate::error::{ToolResult, UcMcpError};
use crate::frame::{evaluate_in_frame, find_in_any_frame};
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
    /// Reject a lower-tier fallback when `explicit_selector` did not resolve.
    /// Defaults to true so a mismatched explicit selector is reported as
    /// `resolved: false` with `fallback: true` and the rejected selector instead
    /// of silently accepting a lookalike match. Set to false to keep the
    /// fallback resolved and receive the same metadata additively.
    #[serde(default = "default_true")]
    pub strict_explicit: bool,
    /// Nested iframe hierarchy the caller expects the element in.
    #[serde(default)]
    pub frame_path: Vec<usize>,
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

/// Attach explicit-selector verification metadata to a resolved payload.
///
/// Tier 1 returns the requested selector verbatim. Tiers 2-4 can resolve a
/// different selector; when an explicit selector was requested and strict mode
/// is on, that fallback is reported as unresolved so a caller never types into
/// or clicks an element it did not name. In permissive mode the fallback stays
/// resolved and the requested/fallback pair is attached for diagnostics.
fn enforce_explicit_selector(
    mut payload: Value,
    explicit_selector: Option<&str>,
    strict: bool,
) -> Value {
    let Some(requested) = explicit_selector
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return payload;
    };
    let Some(map) = payload.as_object_mut() else {
        return payload;
    };
    if map.get("resolved").and_then(Value::as_bool) != Some(true) {
        return payload;
    }
    let resolved_selector = map
        .get("detail")
        .and_then(|detail| detail.get("selector"))
        .and_then(Value::as_str)
        .or_else(|| map.get("selector").and_then(Value::as_str))
        .unwrap_or_default()
        .trim()
        .to_string();
    if resolved_selector == requested {
        return payload;
    }

    let tier = map.get("tier").cloned().unwrap_or(Value::Null);
    let tier_name = map.get("tier_name").cloned().unwrap_or(Value::Null);
    map.insert("requested_selector".to_string(), json!(requested));
    map.insert("fallback_selector".to_string(), json!(resolved_selector));
    map.insert("fallback".to_string(), json!(true));
    map.insert("strict_explicit".to_string(), json!(strict));
    if strict {
        map.insert("resolved".to_string(), json!(false));
        map.insert("rejected_selector".to_string(), json!(resolved_selector));
        map.insert(
            "error".to_string(),
            json!("explicit selector did not resolve; fallback rejected by strict_explicit"),
        );
        if let Some(attempts) = map.get_mut("attempts").and_then(Value::as_array_mut) {
            attempts.push(json!({
                "tier": tier,
                "tier_name": tier_name,
                "selector": resolved_selector,
                "error": "explicit selector did not resolve; fallback rejected by strict_explicit",
            }));
        }
    }
    payload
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

/// The REA field role a request is asking for, when it names one.
///
/// Tier 4 asks the extension for the live map and then narrows it with this, so
/// an `input_field` request never resolves to a submit button that happens to
/// sort first.
fn rea_role_for(element_type: ElementType, explicit: Option<&str>) -> Option<ReaFieldRole> {
    if let Some(field) = explicit.map(str::trim).filter(|value| !value.is_empty()) {
        return match field.to_ascii_lowercase().as_str() {
            "password" => Some(ReaFieldRole::Password),
            "email" | "username" | "user" | "login" => Some(ReaFieldRole::Username),
            "submit" | "next" | "button" => Some(ReaFieldRole::Submit),
            _ => None,
        };
    }
    match element_type {
        ElementType::InputField => Some(ReaFieldRole::Username),
        ElementType::ActionButton => Some(ReaFieldRole::Submit),
        ElementType::NavigationLink | ElementType::CustomElement => None,
    }
}

/// Find a selector inside one requested frame path.
async fn find_in_requested_frame(
    session: &mut uc_browser::CdpSession,
    selector: &str,
    frame_path: &[usize],
) -> Option<Located> {
    let frames = frame_tree(session).await;
    let frame = frames
        .into_iter()
        .find(|frame| frame.indexes == frame_path)?;
    let encoded = serde_json::to_string(selector).ok()?;
    let script = format!("document.querySelector({encoded}) !== null");
    let exists = evaluate_in_frame(session, Some(&frame), &script)
        .await
        .ok()?;
    (exists == Value::Bool(true)).then(|| Located {
        frame: Some(frame),
        selector: selector.to_string(),
    })
}

fn frame_matches(located: &Located, frame_path: &[usize]) -> bool {
    frame_path.is_empty()
        || located
            .frame
            .as_ref()
            .map(|frame| frame.indexes == frame_path)
            .unwrap_or(false)
}

async fn find_verified_in_any_frame(
    session: &mut uc_browser::CdpSession,
    selector: &str,
    description: &str,
) -> Option<Located> {
    let located = find_in_any_frame(session, selector).await?;
    let verdict = verify_render_time(session, &located, description).await;
    verdict.valid.then_some(located)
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
    let element = evaluate_in_frame(session, located.frame.as_ref(), &script)
        .await
        .ok();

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
    let explicit_selector = args
        .explicit_selector
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    // Tier 1: explicit selector.
    if let Some(selector) = explicit_selector {
        let located = if args.frame_path.is_empty() {
            match find_verified_in_any_frame(&mut session.cdp, selector, element_type_name).await {
                Some(located) => Ok(located),
                None => safe_find(&mut session.cdp, selector, timeout, element_type_name).await,
            }
        } else {
            match find_in_requested_frame(&mut session.cdp, selector, &args.frame_path).await {
                Some(located) => {
                    let verdict =
                        verify_render_time(&mut session.cdp, &located, element_type_name).await;
                    if verdict.valid {
                        Ok(located)
                    } else {
                        Err(uc_browser::locators::LocatorError {
                            description: element_type_name.to_string(),
                            selector: selector.to_string(),
                            timeout_secs: timeout.as_secs(),
                        })
                    }
                }
                None => Err(uc_browser::locators::LocatorError {
                    description: element_type_name.to_string(),
                    selector: selector.to_string(),
                    timeout_secs: timeout.as_secs(),
                }),
            }
        };
        match located {
            Ok(located) => {
                let detail = describe(&mut session.cdp, &located, args.verify_render).await;
                return Ok(enforce_explicit_selector(
                    json!({
                        "session_id": session.id,
                        "tier": 1,
                        "tier_name": "explicit_selector",
                        "resolved": true,
                        "element_type": element_type_name,
                        "requested_frame_path": args.frame_path,
                        "detail": detail,
                        "attempts": attempts,
                    }),
                    explicit_selector,
                    args.strict_explicit,
                ));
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
                let located = if args.frame_path.is_empty() {
                    Some(Located::main(candidate.selector.clone()))
                } else {
                    find_in_requested_frame(&mut session.cdp, &candidate.selector, &args.frame_path)
                        .await
                };
                if let Some(located) = located {
                    let detail = describe(&mut session.cdp, &located, args.verify_render).await;
                    return Ok(enforce_explicit_selector(
                        json!({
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
                        }),
                        explicit_selector,
                        args.strict_explicit,
                    ));
                }
                attempts.push(json!({
                    "tier": 2,
                    "tier_name": "heuristic_corpus",
                    "field": field.key(),
                    "error": "selector matched outside the requested frame",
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

    let mut resolved: Option<(Located, u32)> = None;
    for (selector, rank) in &candidates {
        if let Some(located) =
            find_verified_in_any_frame(&mut session.cdp, selector, element_type_name).await
        {
            if frame_matches(&located, &args.frame_path) {
                resolved = Some((located, *rank));
                break;
            }
        }
    }

    match resolved {
        Some((located, rank)) => {
            let detail = describe(&mut session.cdp, &located, args.verify_render).await;
            Ok(enforce_explicit_selector(
                json!({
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
                }),
                explicit_selector,
                args.strict_explicit,
            ))
        }
        None => {
            // Tier 4: the REA extension's live selector map.
            //
            // Tiers 1-3 are static: a selector the caller wrote, a corpus, and a
            // DOM snapshot scored after the fact. The live map is what the page
            // actually contains right now, refreshed in the background by the
            // extension, so it closes the loop on pages whose markup the other
            // three tiers cannot name.
            let wanted = rea_role_for(element_type, args.field.as_deref());
            match live_selectors(&mut session.cdp, false).await {
                Ok(snapshot) => {
                    let mut considered = 0usize;
                    let mut live_hit: Option<(Located, ReaSelectorRecord)> = None;
                    for record in &snapshot.selectors {
                        if !record.visible {
                            continue;
                        }
                        if let Some(role) = wanted {
                            if record.role != role {
                                continue;
                            }
                        }
                        considered += 1;
                        let selector = record.best_selector().to_string();
                        if selector.is_empty() {
                            continue;
                        }
                        if let Some(located) = find_verified_in_any_frame(
                            &mut session.cdp,
                            &selector,
                            element_type_name,
                        )
                        .await
                        {
                            if frame_matches(&located, &args.frame_path) {
                                live_hit = Some((located, record.clone()));
                                break;
                            }
                        }
                    }

                    match live_hit {
                        Some((located, record)) => {
                            let selector = located.selector.clone();
                            let detail =
                                describe(&mut session.cdp, &located, args.verify_render).await;
                            Ok(enforce_explicit_selector(
                                json!({
                                    "session_id": session.id,
                                    "tier": 4,
                                    "tier_name": "rea_live_selectors",
                                    "resolved": true,
                                    "element_type": element_type_name,
                                    "field": wanted.map(|role| role.as_str()),
                                    "selector": selector,
                                    "selector_strategies": {
                                        "canonical_css": record.canonical_css,
                                        "aria": record.aria_selector,
                                        "xpath": record.xpath,
                                        "playwright": record.playwright_locator,
                                        "text": record.text_selector,
                                    },
                                    "live_map": {
                                        "url": snapshot.url,
                                        "age_ms": snapshot.age_ms,
                                        "stale": snapshot.stale,
                                        "total_elements": snapshot.total_elements,
                                        "unique_selectors": snapshot.unique_selectors,
                                        "shadow_roots_pierced": snapshot.shadow_roots_pierced,
                                        "iframes_pierced": snapshot.iframes_pierced,
                                    },
                                    "live_candidates_considered": considered,
                                    "requested_frame_path": args.frame_path,
                                    "detail": detail,
                                    "attempts": attempts,
                                }),
                                explicit_selector,
                                args.strict_explicit,
                            ))
                        }
                        None => {
                            attempts.push(json!({
                                "tier": 4,
                                "tier_name": "rea_live_selectors",
                                "field": wanted.map(|role| role.as_str()),
                                "error": "no live selector matched",
                                "live_candidates_considered": considered,
                                "live_map_age_ms": snapshot.age_ms,
                                "live_map_stale": snapshot.stale,
                            }));
                            Ok(json!({
                                "session_id": session.id,
                                "tier": 4,
                                "tier_name": "rea_live_selectors",
                                "resolved": false,
                                "element_type": element_type_name,
                                "dom_elements_examined": elements.len(),
                                "candidates_considered": candidates.len(),
                                "live_candidates_considered": considered,
                                "requested_frame_path": args.frame_path,
                                "attempts": attempts,
                            }))
                        }
                    }
                }
                Err(error) => {
                    attempts.push(json!({
                        "tier": 4,
                        "tier_name": "rea_live_selectors",
                        "error": error.to_string(),
                    }));
                    Ok(json!({
                        "session_id": session.id,
                        "tier": 4,
                        "tier_name": "rea_live_selectors",
                        "resolved": false,
                        "element_type": element_type_name,
                        "dom_elements_examined": elements.len(),
                        "candidates_considered": candidates.len(),
                        "requested_frame_path": args.frame_path,
                        "attempts": attempts,
                    }))
                }
            }
        }
    }
}

/// Compute each accessibility node's depth from its `parentId` links.
///
/// Chrome's `Accessibility.getFullAXTree` nodes do not carry a `depth` field;
/// the depth has to be derived from the parent chain or `max_depth` would be
/// silently ignored.
fn node_depths(nodes: &[Value]) -> HashMap<String, u32> {
    let mut parents: HashMap<String, Option<String>> = HashMap::new();
    for node in nodes {
        let Some(id) = node.get("nodeId").and_then(Value::as_str) else {
            continue;
        };
        let parent = node
            .get("parentId")
            .and_then(Value::as_str)
            .map(str::to_string);
        parents.insert(id.to_string(), parent);
    }
    let mut depths = HashMap::with_capacity(parents.len());
    for id in parents.keys() {
        let mut depth = 0u32;
        let mut current = id.clone();
        let mut seen = HashSet::new();
        while let Some(Some(parent)) = parents.get(&current) {
            if !seen.insert(current.clone()) || depth > 1024 {
                break;
            }
            depth += 1;
            current = parent.clone();
        }
        depths.insert(id.clone(), depth);
    }
    depths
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

    let depths = node_depths(&nodes);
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
        let node_id = node.get("nodeId").and_then(Value::as_str);
        let depth = node_id
            .and_then(|id| depths.get(id).copied())
            .unwrap_or_default();
        if depth > args.max_depth {
            continue;
        }
        flattened.push(json!({
            "node_id": node.get("nodeId"),
            "parent_id": node.get("parentId"),
            "depth": depth,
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
    fn accessibility_depths_follow_parent_links() {
        let nodes = vec![
            json!({"nodeId": "1"}),
            json!({"nodeId": "2", "parentId": "1"}),
            json!({"nodeId": "3", "parentId": "2"}),
            json!({"nodeId": "4", "parentId": "missing"}),
        ];
        let depths = node_depths(&nodes);
        assert_eq!(depths.get("1"), Some(&0));
        assert_eq!(depths.get("2"), Some(&1));
        assert_eq!(depths.get("3"), Some(&2));
        assert_eq!(depths.get("4"), Some(&1));
    }

    #[test]
    fn tier_four_narrows_by_the_requested_role() {
        assert_eq!(
            rea_role_for(ElementType::InputField, None),
            Some(ReaFieldRole::Username)
        );
        assert_eq!(
            rea_role_for(ElementType::ActionButton, None),
            Some(ReaFieldRole::Submit)
        );
        assert_eq!(rea_role_for(ElementType::NavigationLink, None), None);
        assert_eq!(rea_role_for(ElementType::CustomElement, None), None);

        assert_eq!(
            rea_role_for(ElementType::InputField, Some("password")),
            Some(ReaFieldRole::Password)
        );
        assert_eq!(
            rea_role_for(ElementType::InputField, Some("EMAIL")),
            Some(ReaFieldRole::Username)
        );
        assert_eq!(
            rea_role_for(ElementType::CustomElement, Some("submit")),
            Some(ReaFieldRole::Submit)
        );
        assert_eq!(rea_role_for(ElementType::InputField, Some("unknown")), None);
        assert_eq!(
            rea_role_for(ElementType::InputField, Some("   ")),
            Some(ReaFieldRole::Username)
        );
    }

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

    #[test]
    fn locate_arguments_default_to_strict_explicit() {
        let args: LocateElementArgs =
            serde_json::from_value(json!({"element_type": "input_field"})).expect("defaults");
        assert!(args.strict_explicit);
        assert!(args.verify_render);
        let permissive: LocateElementArgs = serde_json::from_value(json!({
            "element_type": "input_field",
            "explicit_selector": "#email",
            "strict_explicit": false
        }))
        .expect("permissive");
        assert!(!permissive.strict_explicit);
    }

    #[test]
    fn matching_explicit_selector_is_unchanged() {
        let payload = json!({
            "resolved": true,
            "tier": 1,
            "tier_name": "explicit_selector",
            "detail": {"selector": "#email"},
            "attempts": [],
        });
        let guarded = enforce_explicit_selector(payload.clone(), Some(" #email "), true);
        assert_eq!(guarded, payload);
    }

    #[test]
    fn strict_explicit_rejects_a_fallback_selector() {
        let payload = json!({
            "resolved": true,
            "tier": 2,
            "tier_name": "heuristic_corpus",
            "detail": {"selector": "input[name=\"email\"]"},
            "attempts": [],
        });
        let guarded = enforce_explicit_selector(payload, Some("#missing-email"), true);
        assert_eq!(guarded["resolved"], json!(false));
        assert_eq!(guarded["fallback"], json!(true));
        assert_eq!(guarded["strict_explicit"], json!(true));
        assert_eq!(guarded["requested_selector"], json!("#missing-email"));
        assert_eq!(guarded["fallback_selector"], json!("input[name=\"email\"]"));
        assert_eq!(guarded["rejected_selector"], json!("input[name=\"email\"]"));
        assert_eq!(guarded["attempts"].as_array().map(Vec::len), Some(1));
        assert!(guarded["error"]
            .as_str()
            .is_some_and(|error| error.contains("strict_explicit")));
    }

    #[test]
    fn permissive_explicit_reports_the_fallback_and_keeps_resolution() {
        let payload = json!({
            "resolved": true,
            "tier": 4,
            "tier_name": "rea_live_selectors",
            "detail": {"selector": "button[type=\"submit\"]"},
            "attempts": [],
        });
        let guarded = enforce_explicit_selector(payload, Some("#missing-submit"), false);
        assert_eq!(guarded["resolved"], json!(true));
        assert_eq!(guarded["fallback"], json!(true));
        assert_eq!(guarded["strict_explicit"], json!(false));
        assert_eq!(guarded["requested_selector"], json!("#missing-submit"));
        assert_eq!(
            guarded["fallback_selector"],
            json!("button[type=\"submit\"]")
        );
        assert_eq!(guarded["attempts"].as_array().map(Vec::len), Some(0));
    }
}
