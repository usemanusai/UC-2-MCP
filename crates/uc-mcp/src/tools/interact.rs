//! Human biomechanical interaction.
//!
//! Clicks travel along a parametric Bézier path with Langevin micro-tremor and an
//! optional misclick branch; keystrokes follow a Gaussian words-per-minute model
//! modulated by fractional Brownian motion; scrolling uses fBm-normalised
//! increments. All three live in `uc-browser::interaction` and are driven here by
//! the session's persona and seeded RNG.

use rand::Rng;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use uc_browser::interaction::{move_mouse_stealth, scroll, type_text};
use uc_browser::page::{press_key, KEY_ENTER};

use crate::error::{ToolResult, UcMcpError};
use crate::frame::{evaluate_in_frame, find_in_any_frame};
use crate::session::BrowserSession;
use crate::state::ServerState;
use crate::tools::browser::note_call;

/// Interaction modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InteractionAction {
    /// Move the cursor along a Bézier path and click.
    Click,
    /// Focus a field and type with Gaussian WPM jitter.
    Type,
    /// Perform an fBm-modulated scroll gesture.
    Scroll,
}

impl InteractionAction {
    /// Parse the wire name.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "click" => Some(InteractionAction::Click),
            "type" => Some(InteractionAction::Type),
            "scroll" => Some(InteractionAction::Scroll),
            _ => None,
        }
    }

    /// Wire name used in results and logs.
    pub fn as_str(&self) -> &'static str {
        match self {
            InteractionAction::Click => "click",
            InteractionAction::Type => "type",
            InteractionAction::Scroll => "scroll",
        }
    }
}

/// Arguments for `mcp_uc_interact_human`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct InteractHumanArgs {
    /// Session to drive; defaults to the most recent session.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Interaction mode.
    #[schemars(extend("enum" = ["click", "type", "scroll"]))]
    pub action: String,
    /// Resolved CSS selector for the target element.
    #[serde(default)]
    pub selector: Option<String>,
    /// Text payload for `type`.
    #[serde(default)]
    pub text_content: Option<String>,
    /// Absolute X coordinate for `click` when no selector is given.
    #[serde(default)]
    pub target_x: Option<f64>,
    /// Absolute Y coordinate for `click` when no selector is given.
    #[serde(default)]
    pub target_y: Option<f64>,
    /// Allow the 5% misclick-and-recover branch.
    #[serde(default = "default_true")]
    pub allow_misclick: bool,
    /// Clear the field before typing.
    #[serde(default = "default_true")]
    pub clear_first: bool,
    /// Submit the field with Enter after typing.
    #[serde(default)]
    pub submit_after_typing: bool,
}

fn default_true() -> bool {
    true
}

/// Element geometry read back from the page.
struct Target {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// Read an element's viewport rectangle, adding same-origin iframe offsets.
async fn element_rect(session: &mut uc_browser::CdpSession, selector: &str) -> ToolResult<Target> {
    let located = find_in_any_frame(session, selector).await.ok_or_else(|| {
        UcMcpError::InvalidArgument(format!(
            "selector '{selector}' did not resolve in any frame"
        ))
    })?;
    let encoded = serde_json::to_string(selector)?;
    let script = format!(
        "(() => {{ const el = document.querySelector({encoded}); \
         if (!el) return null; \
         el.scrollIntoView({{block: 'center', inline: 'center'}}); \
         const rect = el.getBoundingClientRect(); \
         let x = rect.x; let y = rect.y; let win = window; let crossOrigin = false; \
         while (win !== window.top) {{ \
           let frameElement = null; \
           try {{ frameElement = win.frameElement; }} catch (error) {{ crossOrigin = true; break; }} \
           if (!frameElement) {{ crossOrigin = true; break; }} \
           const frameRect = frameElement.getBoundingClientRect(); \
           x += frameRect.x + frameElement.clientLeft; \
           y += frameRect.y + frameElement.clientTop; win = win.parent; \
         }} \
         return {{ x, y, width: rect.width, height: rect.height, cross_origin: crossOrigin }}; }})()"
    );
    let value = evaluate_in_frame(session, located.frame.as_ref(), &script)
        .await
        .map_err(|error| {
            UcMcpError::Browser(uc_browser::BrowserError::DevTools(error.to_string()))
        })?;
    if value.get("cross_origin").and_then(Value::as_bool) == Some(true) {
        return Err(UcMcpError::InvalidArgument(format!(
            "selector '{selector}' is inside a cross-origin frame; use target_x and target_y"
        )));
    }

    let x = value.get("x").and_then(Value::as_f64);
    let y = value.get("y").and_then(Value::as_f64);
    let width = value.get("width").and_then(Value::as_f64);
    let height = value.get("height").and_then(Value::as_f64);
    match (x, y, width, height) {
        (Some(x), Some(y), Some(width), Some(height)) if width > 0.0 && height > 0.0 => {
            Ok(Target {
                x,
                y,
                width,
                height,
            })
        }
        _ => Err(UcMcpError::InvalidArgument(format!(
            "selector '{selector}' did not resolve to a visible element"
        ))),
    }
}

/// Clear a field in the frame it lives in.
async fn clear_in_frame(session: &mut uc_browser::CdpSession, selector: &str) -> ToolResult<bool> {
    let located = find_in_any_frame(session, selector).await.ok_or_else(|| {
        UcMcpError::InvalidArgument(format!(
            "selector '{selector}' did not resolve in any frame"
        ))
    })?;
    let encoded = serde_json::to_string(selector)?;
    let script = format!(
        "(() => {{ const el = document.querySelector({encoded}); \
         if (!el) return false; el.value = ''; \
         el.dispatchEvent(new Event('input', {{bubbles:true}})); return true; }})()"
    );
    let value = evaluate_in_frame(session, located.frame.as_ref(), &script)
        .await
        .map_err(|error| {
            UcMcpError::Browser(uc_browser::BrowserError::DevTools(error.to_string()))
        })?;
    Ok(value == Value::Bool(true))
}

/// Focus a field in the frame it lives in.
async fn focus_in_frame(session: &mut uc_browser::CdpSession, selector: &str) -> ToolResult<bool> {
    let located = find_in_any_frame(session, selector).await.ok_or_else(|| {
        UcMcpError::InvalidArgument(format!(
            "selector '{selector}' did not resolve in any frame"
        ))
    })?;
    let encoded = serde_json::to_string(selector)?;
    let script = format!(
        "(() => {{ const el = document.querySelector({encoded}); \
         if (!el) return false; el.focus(); return true; }})()"
    );
    let value = evaluate_in_frame(session, located.frame.as_ref(), &script)
        .await
        .map_err(|error| {
            UcMcpError::Browser(uc_browser::BrowserError::DevTools(error.to_string()))
        })?;
    Ok(value == Value::Bool(true))
}

/// Viewport size for picking a plausible cursor origin.
async fn viewport(session: &mut uc_browser::CdpSession) -> (f64, f64) {
    let value = session
        .evaluate(
            "({ width: window.innerWidth, height: window.innerHeight })",
            false,
        )
        .await
        .unwrap_or(Value::Null);
    let width = value.get("width").and_then(Value::as_f64).unwrap_or(1280.0);
    let height = value.get("height").and_then(Value::as_f64).unwrap_or(800.0);
    (width.max(1.0), height.max(1.0))
}

/// Perform one human-like interaction.
pub async fn interact_human(state: &ServerState, args: InteractHumanArgs) -> ToolResult<Value> {
    let action = InteractionAction::parse(&args.action).ok_or_else(|| {
        UcMcpError::InvalidArgument(format!(
            "action must be click, type, or scroll (got '{}')",
            args.action
        ))
    })?;

    let handle = state.sessions.resolve(args.session_id.as_deref()).await?;
    let mut session = handle.lock().await;
    note_call(&mut session);

    let session_id = session.id.clone();
    let persona_label = session.persona.temperament.clone();
    // A hidden tab never paints a frame, and every human-shaped action waits on
    // one, so the tab is focused before anything else happens.
    let foreground = session.cdp.bring_to_front().await.unwrap_or(false);

    match action {
        InteractionAction::Click => {
            let (target, selector) = match args
                .selector
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                Some(selector) => {
                    let rect = element_rect(&mut session.cdp, selector).await?;
                    let target = Target {
                        x: rect.x + rect.width / 2.0,
                        y: rect.y + rect.height / 2.0,
                        width: rect.width,
                        height: rect.height,
                    };
                    (target, Some(selector.to_string()))
                }
                None => match (args.target_x, args.target_y) {
                    (Some(x), Some(y)) => (
                        Target {
                            x,
                            y,
                            width: 24.0,
                            height: 24.0,
                        },
                        None,
                    ),
                    _ => {
                        return Err(UcMcpError::InvalidArgument(
                            "click needs either a selector or both target_x and target_y"
                                .to_string(),
                        ))
                    }
                },
            };

            let (viewport_width, viewport_height) = viewport(&mut session.cdp).await;
            let start = (
                session.rng.random_range(0.0..viewport_width),
                session.rng.random_range(0.0..viewport_height),
            );

            // Split the session into disjoint field borrows: the interaction
            // engine needs the page and the RNG at the same time.
            let BrowserSession { cdp, rng, .. } = &mut *session;
            let outcome = move_mouse_stealth(
                cdp,
                start,
                (target.x, target.y),
                (target.width, target.height),
                args.allow_misclick,
                rng,
            )
            .await?;
            cdp.click_at(target.x, target.y).await?;

            Ok(json!({
                "session_id": session_id,
                "action": "click",
                "selector": selector,
                "persona": persona_label,
                "foreground": foreground,
                "cursor": {
                    "start": {"x": start.0, "y": start.1},
                    "target": {"x": target.x, "y": target.y},
                },
                "path_points": outcome.points,
                "misclicked": outcome.misclicked,
            }))
        }
        InteractionAction::Type => {
            let text = args.text_content.clone().unwrap_or_default();
            if text.is_empty() {
                return Err(UcMcpError::InvalidArgument(
                    "type needs text_content".to_string(),
                ));
            }
            let selector = args
                .selector
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| UcMcpError::InvalidArgument("type needs a selector".to_string()))?;

            if args.clear_first {
                clear_in_frame(&mut session.cdp, selector).await?;
            }
            let focused = focus_in_frame(&mut session.cdp, selector).await?;
            if !focused {
                return Err(UcMcpError::InvalidArgument(format!(
                    "selector '{selector}' could not be focused"
                )));
            }

            let BrowserSession {
                cdp, persona, rng, ..
            } = &mut *session;
            let stats = type_text(cdp, &text, persona, rng).await?;

            if args.submit_after_typing {
                press_key(&mut session.cdp, KEY_ENTER, 0)
                    .await
                    .map_err(|error| {
                        UcMcpError::Browser(uc_browser::BrowserError::DevTools(error))
                    })?;
            }

            Ok(json!({
                "session_id": session_id,
                "action": "type",
                "selector": selector,
                "persona": persona_label,
                "foreground": foreground,
                "characters": stats.characters,
                "wpm": stats.wpm,
                "corrections": stats.corrections,
                "submitted": args.submit_after_typing,
            }))
        }
        InteractionAction::Scroll => {
            let BrowserSession {
                cdp, persona, rng, ..
            } = &mut *session;
            let stats = scroll(cdp, persona, rng).await?;
            Ok(json!({
                "session_id": session_id,
                "action": "scroll",
                "persona": persona_label,
                "foreground": foreground,
                "amount_px": stats.amount,
                "steps": stats.steps,
                "direction": stats.direction,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_parse_from_the_wire_name() {
        assert_eq!(
            InteractionAction::parse("click"),
            Some(InteractionAction::Click)
        );
        assert_eq!(
            InteractionAction::parse(" TYPE "),
            Some(InteractionAction::Type)
        );
        assert_eq!(InteractionAction::parse("hover"), None);
    }

    #[test]
    fn action_wire_names_match_the_schema() {
        assert_eq!(InteractionAction::Click.as_str(), "click");
        assert_eq!(InteractionAction::Type.as_str(), "type");
        assert_eq!(InteractionAction::Scroll.as_str(), "scroll");
    }
}
