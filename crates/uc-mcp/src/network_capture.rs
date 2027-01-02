//! Native CDP network capture: HAR 1.2, API inventory, and OpenAPI 3.1.
//!
//! The recorder ingests the Network domain events buffered by [`CdpSession`]
//! across a session's whole lifetime. It is attached before the first
//! navigation, so the launch document, XHR/fetch calls, WebSocket traffic, and
//! server-sent events are all captured. Response bodies are fetched on demand
//! with `Network.getResponseBody` because Chrome retains them only while the
//! page is alive.
//!
//! Every artifact is redacted before it leaves this module: sensitive headers
//! and cookies, sensitive query/form parameters, and sensitive JSON keys are
//! replaced with `<REDACTED>`. The raw request/response bodies are never
//! returned to a caller.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::time::{Duration, Instant};

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Map, Value};

use uc_browser::CdpSession;

use crate::error::{ToolResult, UcMcpError};
use crate::redact::redact_text;

/// Default cap on recorded requests per session.
pub const DEFAULT_MAX_NETWORK_ENTRIES: usize = 1000;
/// Default cap on a captured request or response body, in bytes.
pub const DEFAULT_MAX_BODY_BYTES: usize = 2_000_000;
/// Default idle window for the event pump, in milliseconds.
pub const DEFAULT_CAPTURE_IDLE_MS: u64 = 500;
/// Default maximum window for the event pump, in milliseconds.
pub const DEFAULT_CAPTURE_MAX_MS: u64 = 5_000;

const MAX_WS_FRAMES: usize = 5_000;
const MAX_SSE_MESSAGES: usize = 5_000;
const MAX_WS_FRAME_BYTES: usize = 64_000;

/// One HTTP header name/value pair.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeaderPair {
    /// Header name as Chrome reported it.
    pub name: String,
    /// Header value.
    pub value: String,
}

/// Captured request side of one network exchange.
#[derive(Debug, Clone, Default)]
pub struct NetworkRequest {
    /// HTTP method, uppercased.
    pub method: String,
    /// Request URL.
    pub url: String,
    /// Headers from `Network.requestWillBeSent`.
    pub headers: Vec<HeaderPair>,
    /// Full headers from `Network.requestWillBeSentExtraInfo`.
    pub extra_headers: Vec<HeaderPair>,
    /// Request body, when present.
    pub post_data: Option<String>,
    /// Whether Chrome reported a request body.
    pub has_post_data: bool,
}

/// Captured response side of one network exchange.
#[derive(Debug, Clone, Default)]
pub struct NetworkResponse {
    /// HTTP status code.
    pub status: Option<u16>,
    /// HTTP status text.
    pub status_text: Option<String>,
    /// Headers from `Network.responseReceived`.
    pub headers: Vec<HeaderPair>,
    /// MIME type reported by Chrome.
    pub mime_type: Option<String>,
    /// Remote IP address.
    pub remote_ip: Option<String>,
    /// HTTP protocol (for example `h2`).
    pub protocol: Option<String>,
    /// CDP timing object.
    pub timing: Option<Value>,
    /// CDP connection id.
    pub connection_id: Option<String>,
}

/// A response body fetched with `Network.getResponseBody`.
#[derive(Debug, Clone, Default)]
pub struct CapturedBody {
    /// Body text, already redacted when it is text; base64 when binary.
    pub text: Option<String>,
    /// Whether `text` is base64 encoded.
    pub base64_encoded: bool,
    /// Original body length in bytes/chars as reported by Chrome.
    pub size: Option<u64>,
    /// Response MIME type.
    pub mime_type: Option<String>,
    /// Whether the body was truncated at the configured cap.
    pub truncated: bool,
    /// Error from `Network.getResponseBody`, when it could not be read.
    pub error: Option<String>,
}

/// One recorded HTTP exchange.
#[derive(Debug, Clone, Default)]
pub struct NetworkEntry {
    /// CDP request id (the active one for redirect hops).
    pub request_id: String,
    /// Request data.
    pub request: NetworkRequest,
    /// Response data.
    pub response: Option<NetworkResponse>,
    /// Headers from `Network.responseReceivedExtraInfo`.
    pub response_extra_headers: Vec<HeaderPair>,
    /// Status override from `Network.responseReceivedExtraInfo`.
    pub response_extra_status: Option<u16>,
    /// Monotonic CDP timestamp at request start.
    pub started_timestamp: f64,
    /// Wall-clock timestamp at request start.
    pub wall_time: Option<f64>,
    /// Monotonic CDP timestamp at load finish or failure.
    pub finished_timestamp: Option<f64>,
    /// Encoded response size reported by `Network.loadingFinished`.
    pub encoded_data_length: Option<f64>,
    /// Bytes reported by `Network.dataReceived`.
    pub data_received: u64,
    /// Whether the request failed.
    pub failed: bool,
    /// Failure text.
    pub failure_reason: Option<String>,
    /// Whether the request was cancelled.
    pub canceled: bool,
    /// CDP blocked reason, when Chrome blocked it.
    pub blocked_reason: Option<String>,
    /// CDP resource type (Document, XHR, Fetch, ...).
    pub resource_type: Option<String>,
    /// CDP initiator object.
    pub initiator: Option<Value>,
    /// Captured response body.
    pub body: Option<CapturedBody>,
}

/// One WebSocket frame.
#[derive(Debug, Clone, Default)]
pub struct WebSocketFrame {
    /// `sent` or `received`.
    pub direction: String,
    /// CDP timestamp.
    pub timestamp: f64,
    /// Frame opcode.
    pub opcode: Option<u64>,
    /// Mask flag.
    pub mask: Option<bool>,
    /// Payload data.
    pub payload_data: String,
    /// Whether the payload was truncated for storage.
    pub truncated: bool,
}

/// One captured WebSocket connection.
#[derive(Debug, Clone, Default)]
pub struct WebSocketEntry {
    /// CDP request id.
    pub request_id: String,
    /// WebSocket URL.
    pub url: String,
    /// CDP initiator object.
    pub initiator: Option<Value>,
    /// Creation timestamp.
    pub created_timestamp: f64,
    /// Handshake request headers.
    pub handshake_request_headers: Vec<HeaderPair>,
    /// Handshake request timestamp.
    pub handshake_request_timestamp: Option<f64>,
    /// Handshake response status.
    pub handshake_response_status: Option<u16>,
    /// Handshake response headers.
    pub handshake_response_headers: Vec<HeaderPair>,
    /// Frames sent and received.
    pub frames: Vec<WebSocketFrame>,
    /// Whether the frame list hit its cap.
    pub frames_truncated: bool,
    /// Whether the socket closed.
    pub closed: bool,
    /// Close timestamp.
    pub closed_timestamp: Option<f64>,
    /// Frame error text.
    pub error: Option<String>,
}

/// One server-sent event message.
#[derive(Debug, Clone, Default)]
pub struct EventSourceMessage {
    /// CDP timestamp.
    pub timestamp: f64,
    /// Event name.
    pub event_name: Option<String>,
    /// Event id.
    pub event_id: Option<String>,
    /// Event data.
    pub data: String,
}

/// One captured EventSource connection.
#[derive(Debug, Clone, Default)]
pub struct EventSourceEntry {
    /// CDP request id.
    pub request_id: String,
    /// Request URL resolved from the matching network entry.
    pub url: String,
    /// Messages received.
    pub messages: Vec<EventSourceMessage>,
    /// Whether the message list hit its cap.
    pub messages_truncated: bool,
}

/// Session-wide network recorder.
#[derive(Debug, Clone)]
pub struct NetworkRecorder {
    /// When the recorder was created.
    pub started_at: DateTime<Utc>,
    entries: Vec<NetworkEntry>,
    active: HashMap<String, usize>,
    websockets: Vec<WebSocketEntry>,
    websocket_active: HashMap<String, usize>,
    event_sources: Vec<EventSourceEntry>,
    event_source_active: HashMap<String, usize>,
    /// Maximum number of HTTP entries retained.
    pub max_entries: usize,
    /// Whether an entry was dropped because the cap was reached.
    pub truncated: bool,
    /// Number of CDP events ingested.
    pub events_ingested: u64,
}

impl Default for NetworkRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl NetworkRecorder {
    /// Create an empty recorder with the default cap.
    pub fn new() -> Self {
        Self {
            started_at: Utc::now(),
            entries: Vec::new(),
            active: HashMap::new(),
            websockets: Vec::new(),
            websocket_active: HashMap::new(),
            event_sources: Vec::new(),
            event_source_active: HashMap::new(),
            max_entries: DEFAULT_MAX_NETWORK_ENTRIES,
            truncated: false,
            events_ingested: 0,
        }
    }

    /// Set the HTTP entry cap, dropping the oldest excess entries.
    pub fn set_max_entries(&mut self, max_entries: usize) {
        let max = max_entries.max(1);
        self.max_entries = max;
        if self.entries.len() > max {
            self.entries.truncate(max);
            self.truncated = true;
            self.active.clear();
            for (index, entry) in self.entries.iter().enumerate() {
                self.active.insert(entry.request_id.clone(), index);
            }
        }
    }

    /// Clear captured data and restart the recorder clock.
    pub fn reset(&mut self) {
        self.started_at = Utc::now();
        self.entries.clear();
        self.active.clear();
        self.websockets.clear();
        self.websocket_active.clear();
        self.event_sources.clear();
        self.event_source_active.clear();
        self.truncated = false;
        self.events_ingested = 0;
    }

    /// Number of HTTP entries recorded.
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// Recorded HTTP entries, in capture order.
    pub fn entries(&self) -> &[NetworkEntry] {
        &self.entries
    }

    /// Recorded WebSocket connections.
    pub fn websockets(&self) -> &[WebSocketEntry] {
        &self.websockets
    }

    /// Recorded EventSource connections.
    pub fn event_sources(&self) -> &[EventSourceEntry] {
        &self.event_sources
    }

    /// Ingest a batch of CDP events.
    pub fn ingest_events(&mut self, events: &[Value]) {
        for event in events {
            self.ingest_event(event);
        }
    }

    /// Ingest one CDP event.
    pub fn ingest_event(&mut self, event: &Value) {
        let Some(method) = event.get("method").and_then(Value::as_str) else {
            return;
        };
        let params = event.get("params").unwrap_or(&Value::Null);
        self.events_ingested = self.events_ingested.saturating_add(1);
        match method {
            "Network.requestWillBeSent" => self.on_request_will_be_sent(params),
            "Network.requestWillBeSentExtraInfo" => self.on_request_extra_info(params),
            "Network.responseReceived" => self.on_response_received(params),
            "Network.responseReceivedExtraInfo" => self.on_response_extra_info(params),
            "Network.loadingFinished" => self.on_loading_finished(params),
            "Network.loadingFailed" => self.on_loading_failed(params),
            "Network.dataReceived" => self.on_data_received(params),
            "Network.webSocketCreated" => self.on_web_socket_created(params),
            "Network.webSocketWillSendHandshakeRequest" => {
                self.on_web_socket_handshake_request(params)
            }
            "Network.webSocketHandshakeResponseReceived" => {
                self.on_web_socket_handshake_response(params)
            }
            "Network.webSocketFrameSent" => self.on_web_socket_frame(params, "sent"),
            "Network.webSocketFrameReceived" => self.on_web_socket_frame(params, "received"),
            "Network.webSocketFrameError" => self.on_web_socket_frame_error(params),
            "Network.webSocketClosed" => self.on_web_socket_closed(params),
            "Network.eventSourceMessageReceived" => self.on_event_source_message(params),
            _ => {}
        }
    }

    fn monotonic_now(&self) -> f64 {
        let elapsed = Utc::now().signed_duration_since(self.started_at);
        elapsed.num_milliseconds() as f64 / 1000.0
    }

    fn entry_mut(&mut self, request_id: &str) -> Option<&mut NetworkEntry> {
        let index = *self.active.get(request_id)?;
        self.entries.get_mut(index)
    }

    fn on_request_will_be_sent(&mut self, params: &Value) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let request_id = request_id.to_string();
        let request = params.get("request").cloned().unwrap_or(Value::Null);
        let url = request
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if url.is_empty() {
            return;
        }
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("GET")
            .to_ascii_uppercase();
        let headers = parse_headers(request.get("headers"));
        let post_data = extract_post_data(&request);
        let has_post_data = request
            .get("hasPostData")
            .and_then(Value::as_bool)
            .unwrap_or(post_data.is_some());
        let timestamp = params
            .get("timestamp")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| self.monotonic_now());
        let wall_time = params.get("wallTime").and_then(Value::as_f64);
        let resource_type = params
            .get("type")
            .and_then(Value::as_str)
            .map(str::to_string);
        let initiator = params.get("initiator").cloned();

        if let Some(&index) = self.active.get(&request_id) {
            let redirect = params.get("redirectResponse");
            let same_request = {
                let existing = &self.entries[index];
                existing.request.url == url
                    && existing.request.method == method
                    && existing.response.is_none()
            };
            if redirect.is_none() && same_request {
                let existing = &mut self.entries[index];
                existing.request.headers = headers;
                existing.request.post_data = post_data;
                existing.request.has_post_data = has_post_data;
                existing.started_timestamp = timestamp;
                existing.wall_time = wall_time.or(existing.wall_time);
                existing.resource_type = resource_type.or_else(|| existing.resource_type.clone());
                existing.initiator = initiator.or_else(|| existing.initiator.clone());
                return;
            }
            let existing = &mut self.entries[index];
            if let Some(redirect) = redirect {
                if existing.response.is_none() {
                    existing.response = Some(parse_response(redirect));
                }
            }
            existing.finished_timestamp = Some(timestamp);
        }

        if self.entries.len() >= self.max_entries {
            self.truncated = true;
            return;
        }
        let index = self.entries.len();
        self.entries.push(NetworkEntry {
            request_id: request_id.clone(),
            request: NetworkRequest {
                method,
                url,
                headers,
                extra_headers: Vec::new(),
                post_data,
                has_post_data,
            },
            response: None,
            response_extra_headers: Vec::new(),
            response_extra_status: None,
            started_timestamp: timestamp,
            wall_time,
            finished_timestamp: None,
            encoded_data_length: None,
            data_received: 0,
            failed: false,
            failure_reason: None,
            canceled: false,
            blocked_reason: None,
            resource_type,
            initiator,
            body: None,
        });
        self.active.insert(request_id, index);
    }

    fn on_request_extra_info(&mut self, params: &Value) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        if let Some(entry) = self.entry_mut(request_id) {
            entry.request.extra_headers = parse_headers(params.get("headers"));
        }
    }

    fn on_response_received(&mut self, params: &Value) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let response = params.get("response").cloned().unwrap_or(Value::Null);
        let resource_type = params
            .get("type")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(entry) = self.entry_mut(request_id) {
            entry.response = Some(parse_response(&response));
            if resource_type.is_some() {
                entry.resource_type = resource_type;
            }
        }
    }

    fn on_response_extra_info(&mut self, params: &Value) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let headers = parse_headers(params.get("headers"));
        let status = params
            .get("statusCode")
            .and_then(Value::as_u64)
            .map(|value| value as u16);
        if let Some(entry) = self.entry_mut(request_id) {
            entry.response_extra_headers = headers;
            entry.response_extra_status = status;
        }
    }

    fn on_loading_finished(&mut self, params: &Value) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let timestamp = params.get("timestamp").and_then(Value::as_f64);
        let encoded = params.get("encodedDataLength").and_then(Value::as_f64);
        if let Some(entry) = self.entry_mut(request_id) {
            entry.finished_timestamp = timestamp.or(entry.finished_timestamp);
            entry.encoded_data_length = encoded;
        }
    }

    fn on_loading_failed(&mut self, params: &Value) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let timestamp = params.get("timestamp").and_then(Value::as_f64);
        let reason = params
            .get("errorText")
            .and_then(Value::as_str)
            .map(str::to_string);
        let canceled = params
            .get("canceled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let blocked = params
            .get("blockedReason")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(entry) = self.entry_mut(request_id) {
            entry.failed = true;
            entry.failure_reason = reason;
            entry.canceled = canceled;
            entry.blocked_reason = blocked;
            entry.finished_timestamp = timestamp.or(entry.finished_timestamp);
        }
    }

    fn on_data_received(&mut self, params: &Value) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let length = params
            .get("dataLength")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if let Some(entry) = self.entry_mut(request_id) {
            entry.data_received = entry.data_received.saturating_add(length);
        }
    }

    fn on_web_socket_created(&mut self, params: &Value) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        if self.websocket_active.contains_key(request_id) {
            return;
        }
        let timestamp = params
            .get("timestamp")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| self.monotonic_now());
        let url = params
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let index = self.websockets.len();
        self.websockets.push(WebSocketEntry {
            request_id: request_id.to_string(),
            url,
            initiator: params.get("initiator").cloned(),
            created_timestamp: timestamp,
            ..WebSocketEntry::default()
        });
        self.websocket_active.insert(request_id.to_string(), index);
    }

    fn web_socket_mut(&mut self, request_id: &str) -> Option<&mut WebSocketEntry> {
        let index = *self.websocket_active.get(request_id)?;
        self.websockets.get_mut(index)
    }

    fn on_web_socket_handshake_request(&mut self, params: &Value) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let request = params.get("request").cloned().unwrap_or(Value::Null);
        let headers = parse_headers(request.get("headers"));
        let timestamp = params.get("timestamp").and_then(Value::as_f64);
        if let Some(socket) = self.web_socket_mut(request_id) {
            socket.handshake_request_headers = headers;
            socket.handshake_request_timestamp = timestamp;
        }
    }

    fn on_web_socket_handshake_response(&mut self, params: &Value) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let response = params.get("response").cloned().unwrap_or(Value::Null);
        let status = response
            .get("status")
            .and_then(Value::as_u64)
            .map(|value| value as u16);
        let headers = parse_headers(response.get("headers"));
        if let Some(socket) = self.web_socket_mut(request_id) {
            socket.handshake_response_status = status;
            socket.handshake_response_headers = headers;
        }
    }

    fn on_web_socket_frame(&mut self, params: &Value, direction: &str) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let response = params.get("response").cloned().unwrap_or(Value::Null);
        let timestamp = params
            .get("timestamp")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| self.monotonic_now());
        let opcode = response.get("opcode").and_then(Value::as_u64);
        let mask = response.get("mask").and_then(Value::as_bool);
        let payload = response
            .get("payloadData")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let (payload_data, truncated) = truncate_owned(payload, MAX_WS_FRAME_BYTES);
        if let Some(socket) = self.web_socket_mut(request_id) {
            if socket.frames.len() >= MAX_WS_FRAMES {
                socket.frames_truncated = true;
                return;
            }
            socket.frames.push(WebSocketFrame {
                direction: direction.to_string(),
                timestamp,
                opcode,
                mask,
                payload_data,
                truncated,
            });
        }
    }

    fn on_web_socket_frame_error(&mut self, params: &Value) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let error = params
            .get("errorMessage")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(socket) = self.web_socket_mut(request_id) {
            socket.error = error;
        }
    }

    fn on_web_socket_closed(&mut self, params: &Value) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let timestamp = params.get("timestamp").and_then(Value::as_f64);
        if let Some(socket) = self.web_socket_mut(request_id) {
            socket.closed = true;
            socket.closed_timestamp = timestamp;
        }
    }

    fn on_event_source_message(&mut self, params: &Value) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let timestamp = params
            .get("timestamp")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| self.monotonic_now());
        let event_name = params
            .get("eventName")
            .and_then(Value::as_str)
            .map(str::to_string);
        let event_id = params
            .get("eventId")
            .and_then(Value::as_str)
            .map(str::to_string);
        let data = params
            .get("data")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let index = if let Some(index) = self.event_source_active.get(request_id) {
            *index
        } else {
            let url = self
                .entries
                .iter()
                .find(|entry| entry.request_id == request_id)
                .map(|entry| entry.request.url.clone())
                .unwrap_or_default();
            let index = self.event_sources.len();
            self.event_sources.push(EventSourceEntry {
                request_id: request_id.to_string(),
                url,
                messages: Vec::new(),
                messages_truncated: false,
            });
            self.event_source_active
                .insert(request_id.to_string(), index);
            index
        };
        if let Some(source) = self.event_sources.get_mut(index) {
            if source.messages.len() >= MAX_SSE_MESSAGES {
                source.messages_truncated = true;
                return;
            }
            source.messages.push(EventSourceMessage {
                timestamp,
                event_name,
                event_id,
                data,
            });
        }
    }

    /// Lightweight status for tool responses.
    pub fn summary(&self) -> Value {
        json!({
            "started_at": format_time(self.started_at),
            "requests": self.entries.len(),
            "completed": self.entries.iter().filter(|entry| entry.finished_timestamp.is_some()).count(),
            "failed": self.entries.iter().filter(|entry| entry.failed).count(),
            "responses": self.entries.iter().filter(|entry| entry.response.is_some()).count(),
            "bodies_captured": self.entries.iter().filter(|entry| entry.body.as_ref().and_then(|body| body.text.as_ref()).is_some()).count(),
            "body_errors": self.entries.iter().filter(|entry| entry.body.as_ref().and_then(|body| body.error.as_ref()).is_some()).count(),
            "websockets": self.websockets.len(),
            "event_sources": self.event_sources.len(),
            "events_ingested": self.events_ingested,
            "truncated": self.truncated,
            "max_entries": self.max_entries,
        })
    }

    /// Build a HAR 1.2 document for every recorded exchange.
    pub fn to_har(&self, page_title: &str, include_bodies: bool) -> Value {
        let page_id = "page_1";
        let page_started = self
            .entries
            .first()
            .and_then(|entry| entry.wall_time)
            .and_then(wall_time_to_datetime)
            .unwrap_or(self.started_at);
        let mut entries = Vec::with_capacity(self.entries.len());
        let base_monotonic = self
            .entries
            .first()
            .map(|entry| entry.started_timestamp)
            .unwrap_or(0.0);
        let base_wall = self
            .entries
            .first()
            .and_then(|entry| entry.wall_time)
            .unwrap_or_else(|| self.started_at.timestamp_millis() as f64 / 1000.0);
        for entry in &self.entries {
            entries.push(har_entry(
                entry,
                page_id,
                base_monotonic,
                base_wall,
                include_bodies,
            ));
        }
        let page = json!({
            "id": page_id,
            "startedDateTime": format_time(page_started),
            "title": page_title,
            "pageTimings": {
                "onContentLoad": -1,
                "onLoad": -1
            }
        });
        json!({
            "log": {
                "version": "1.2",
                "creator": {
                    "name": "uc-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "pages": [page],
                "entries": entries
            }
        })
    }

    /// Build the API inventory, including inferred request/response schemas.
    pub fn to_api(&self) -> Value {
        let collected = self.collect_endpoints();
        let endpoints: Vec<Value> = collected
            .endpoints
            .values()
            .map(EndpointAccumulator::to_json)
            .collect();
        let graphql: Vec<Value> = collected
            .endpoints
            .values()
            .filter(|endpoint| !endpoint.graphql_operations.is_empty())
            .map(|endpoint| {
                let operations: Vec<Value> =
                    endpoint.graphql_operations.values().cloned().collect();
                json!({
                    "url": redacted_url(&endpoint.sample_url),
                    "operations": operations
                })
            })
            .collect();
        json!({
            "generated_at": format_time(Utc::now()),
            "summary": {
                "requests": self.entries.len(),
                "api_endpoints": collected.endpoints.len(),
                "websockets": self.websockets.len(),
                "event_sources": self.event_sources.len(),
                "truncated": self.truncated
            },
            "endpoints": endpoints,
            "graphql": graphql,
            "websockets": self.websockets_json(),
            "event_sources": self.event_sources_json()
        })
    }

    /// Build an OpenAPI 3.1 document from the recorded API traffic.
    pub fn to_openapi(&self) -> Value {
        let collected = self.collect_endpoints();
        let mut paths = Map::new();
        let mut security_schemes = Map::new();
        let mut servers: BTreeSet<String> = BTreeSet::new();
        for endpoint in collected.endpoints.values() {
            servers.insert(endpoint.origin.clone());
            for (name, scheme) in &endpoint.security_schemes {
                security_schemes.insert(name.clone(), scheme.clone());
            }
            let method = endpoint.method.to_ascii_lowercase();
            let path_entry = paths
                .entry(endpoint.path_template.clone())
                .or_insert_with(|| Value::Object(Map::new()));
            let path_object = path_entry
                .as_object_mut()
                .expect("path entry is always an object");
            path_object.insert(method.clone(), endpoint.to_openapi_operation(&method));
        }
        let mut root = Map::new();
        root.insert("openapi".to_string(), json!("3.1.0"));
        root.insert(
            "info".to_string(),
            json!({
                "title": "UC-2-MCP discovered API",
                "version": env!("CARGO_PKG_VERSION"),
                "description": "Generated from live CDP network traffic. Sensitive values are redacted; schemas are inferred from captured samples."
            }),
        );
        if !servers.is_empty() {
            root.insert(
                "servers".to_string(),
                Value::Array(servers.into_iter().map(|url| json!({"url": url})).collect()),
            );
        }
        root.insert("paths".to_string(), Value::Object(paths));
        let mut components = Map::new();
        components.insert(
            "securitySchemes".to_string(),
            Value::Object(security_schemes),
        );
        root.insert("components".to_string(), Value::Object(components));
        if !self.websockets.is_empty() {
            root.insert(
                "x-websockets".to_string(),
                Value::Array(self.websockets_json()),
            );
        }
        if !self.event_sources.is_empty() {
            root.insert(
                "x-event-sources".to_string(),
                Value::Array(self.event_sources_json()),
            );
        }
        Value::Object(root)
    }

    fn collect_endpoints(&self) -> CollectedEndpoints {
        let mut endpoints: BTreeMap<String, EndpointAccumulator> = BTreeMap::new();
        for entry in &self.entries {
            if !is_api_candidate(entry) {
                continue;
            }
            let (origin, path, query, _, _) = parse_url_parts(&entry.request.url);
            let path_template = path_template(&path);
            let method = entry.request.method.to_ascii_uppercase();
            let key = format!("{method} {origin}{path_template}");
            let accumulator = endpoints.entry(key).or_insert_with(|| {
                EndpointAccumulator::new(
                    method.clone(),
                    origin.clone(),
                    path_template.clone(),
                    path.clone(),
                    redacted_url(&entry.request.url),
                )
            });
            accumulator.add_entry(entry, &query);
        }
        CollectedEndpoints { endpoints }
    }

    fn websockets_json(&self) -> Vec<Value> {
        self.websockets
            .iter()
            .map(|socket| {
                let frames: Vec<Value> = socket
                    .frames
                    .iter()
                    .map(|frame| {
                        let payload = redact_body(&frame.payload_data, None);
                        json!({
                            "direction": frame.direction,
                            "timestamp": frame.timestamp,
                            "opcode": frame.opcode,
                            "mask": frame.mask,
                            "payload_data": payload,
                            "truncated": frame.truncated
                        })
                    })
                    .collect();
                json!({
                    "request_id": socket.request_id,
                    "url": redacted_url(&socket.url),
                    "created_timestamp": socket.created_timestamp,
                    "handshake_request_headers": har_headers(&socket.handshake_request_headers),
                    "handshake_request_timestamp": socket.handshake_request_timestamp,
                    "handshake_response_status": socket.handshake_response_status,
                    "handshake_response_headers": har_headers(&socket.handshake_response_headers),
                    "frames": frames,
                    "frames_truncated": socket.frames_truncated,
                    "closed": socket.closed,
                    "closed_timestamp": socket.closed_timestamp,
                    "error": socket.error
                })
            })
            .collect()
    }

    fn event_sources_json(&self) -> Vec<Value> {
        self.event_sources
            .iter()
            .map(|source| {
                let messages: Vec<Value> = source
                    .messages
                    .iter()
                    .map(|message| {
                        json!({
                            "timestamp": message.timestamp,
                            "event_name": message.event_name,
                            "event_id": message.event_id,
                            "data": redact_body(&message.data, None)
                        })
                    })
                    .collect();
                json!({
                    "request_id": source.request_id,
                    "url": redacted_url(&source.url),
                    "messages": messages,
                    "messages_truncated": source.messages_truncated
                })
            })
            .collect()
    }
}

struct CollectedEndpoints {
    endpoints: BTreeMap<String, EndpointAccumulator>,
}

#[derive(Default)]
struct ResponseAccumulator {
    description: Option<String>,
    content: BTreeMap<String, Vec<Value>>,
}

struct EndpointAccumulator {
    method: String,
    origin: String,
    path_template: String,
    path: String,
    sample_url: String,
    count: u64,
    query_values: BTreeMap<String, Vec<String>>,
    request_headers: BTreeSet<String>,
    auth_headers: BTreeSet<String>,
    request_mimes: BTreeSet<String>,
    request_schemas: Vec<Value>,
    responses: BTreeMap<String, ResponseAccumulator>,
    resource_types: BTreeSet<String>,
    graphql_operations: BTreeMap<String, Value>,
    security_schemes: BTreeMap<String, Value>,
}

impl EndpointAccumulator {
    fn new(
        method: String,
        origin: String,
        path_template: String,
        path: String,
        sample_url: String,
    ) -> Self {
        Self {
            method,
            origin,
            path_template,
            path,
            sample_url,
            count: 0,
            query_values: BTreeMap::new(),
            request_headers: BTreeSet::new(),
            auth_headers: BTreeSet::new(),
            request_mimes: BTreeSet::new(),
            request_schemas: Vec::new(),
            responses: BTreeMap::new(),
            resource_types: BTreeSet::new(),
            graphql_operations: BTreeMap::new(),
            security_schemes: BTreeMap::new(),
        }
    }

    fn add_entry(&mut self, entry: &NetworkEntry, query: &str) {
        self.count = self.count.saturating_add(1);
        if let Some(resource_type) = &entry.resource_type {
            self.resource_types.insert(resource_type.clone());
        }
        let request_headers = effective_request_headers(entry);
        for header in &request_headers {
            if header.name.starts_with(':') {
                continue;
            }
            let name = header.name.to_ascii_lowercase();
            self.request_headers.insert(name.clone());
            if is_auth_header(&name) {
                self.auth_headers.insert(name.clone());
            }
            for (scheme_name, scheme) in security_schemes_for_header(&header.name, &header.value) {
                self.security_schemes.insert(scheme_name, scheme);
            }
        }
        let query_pairs = parse_query_pairs(query);
        for (name, value) in redact_query_pairs(&query_pairs) {
            self.query_values.entry(name).or_default().push(value);
        }
        let request_mime = header_value(&request_headers, "content-type").unwrap_or_default();
        if let Some(post_data) = &entry.request.post_data {
            let redacted = redact_body(post_data, Some(&request_mime));
            if !request_mime.is_empty() {
                self.request_mimes.insert(request_mime.clone());
            }
            self.request_schemas
                .push(infer_body_schema(&redacted, &request_mime));
            if let Some(operation) = graphql_operation(&redacted) {
                let name = operation
                    .get("operation_name")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .unwrap_or("anonymous")
                    .to_string();
                self.graphql_operations.insert(name, operation);
            }
        }
        let response_headers = effective_response_headers(entry);
        let status = response_status(entry);
        let status_key = status.to_string();
        let response_mime = entry
            .response
            .as_ref()
            .and_then(|response| response.mime_type.clone())
            .or_else(|| header_value(&response_headers, "content-type"))
            .unwrap_or_default();
        let response_description = entry
            .response
            .as_ref()
            .and_then(|response| response.status_text.clone())
            .filter(|text| !text.trim().is_empty());
        let response_acc = self.responses.entry(status_key).or_default();
        if response_acc.description.is_none() {
            response_acc.description = response_description;
        }
        let schema = if let Some(body) = &entry.body {
            if let Some(text) = &body.text {
                if body.base64_encoded {
                    Some(json!({"type": "string", "format": "binary"}))
                } else {
                    Some(infer_body_schema(text, &response_mime))
                }
            } else {
                None
            }
        } else {
            None
        };
        if schema.is_some() || !response_mime.is_empty() {
            let mime = if response_mime.is_empty() {
                "application/octet-stream".to_string()
            } else {
                response_mime
            };
            let schemas = response_acc.content.entry(mime).or_default();
            schemas.push(schema.unwrap_or_else(|| json!({})));
        }
    }

    fn query_parameters(&self) -> Vec<Value> {
        self.query_values
            .iter()
            .map(|(name, values)| {
                let schemas: Vec<Value> = values
                    .iter()
                    .map(|value| infer_string_schema(value))
                    .collect();
                let schema = merge_all_schemas(&schemas);
                json!({
                    "name": name,
                    "in": "query",
                    "required": false,
                    "schema": schema
                })
            })
            .collect()
    }

    fn request_body_schema(&self) -> Option<Value> {
        if self.request_schemas.is_empty() {
            return None;
        }
        Some(merge_all_schemas(&self.request_schemas))
    }

    fn responses_json(&self) -> Value {
        let mut responses = Map::new();
        for (status, response) in &self.responses {
            let description = response
                .description
                .clone()
                .unwrap_or_else(|| status_description(status));
            let mut content = Map::new();
            for (mime, schemas) in &response.content {
                let schema = merge_all_schemas(schemas);
                content.insert(mime.clone(), json!({"schema": schema}));
            }
            let mut object = Map::new();
            object.insert("description".to_string(), json!(description));
            if !content.is_empty() {
                object.insert("content".to_string(), Value::Object(content));
            }
            responses.insert(status.clone(), Value::Object(object));
        }
        if responses.is_empty() {
            responses.insert(
                "default".to_string(),
                json!({"description": "Response (no response metadata captured)"}),
            );
        }
        Value::Object(responses)
    }

    fn to_json(&self) -> Value {
        let query_parameters: Vec<Value> = self
            .query_parameters()
            .into_iter()
            .map(|mut parameter| {
                if let Some(object) = parameter.as_object_mut() {
                    object.remove("in");
                    object.remove("required");
                }
                parameter
            })
            .collect();
        let graphql: Vec<Value> = self.graphql_operations.values().cloned().collect();
        json!({
            "method": self.method,
            "origin": self.origin,
            "path": self.path,
            "path_template": self.path_template,
            "sample_url": self.sample_url,
            "count": self.count,
            "resource_types": self.resource_types,
            "query_parameters": query_parameters,
            "request_headers": self.request_headers,
            "auth_headers": self.auth_headers,
            "request_mime_types": self.request_mimes,
            "request_body_schema": self.request_body_schema(),
            "responses": self.responses_json(),
            "graphql_operations": graphql
        })
    }

    fn to_openapi_operation(&self, method_lower: &str) -> Value {
        let mut parameters = Vec::new();
        for segment in self.path_template.split('/') {
            if segment.starts_with('{') && segment.ends_with('}') && segment.len() > 2 {
                let name = &segment[1..segment.len() - 1];
                parameters.push(json!({
                    "name": name,
                    "in": "path",
                    "required": true,
                    "schema": {"type": "string"}
                }));
            }
        }
        parameters.extend(self.query_parameters());
        let operation_id = format!(
            "{}{}",
            method_lower,
            sanitize_operation_id(&self.path_template)
        );
        let mut operation = Map::new();
        operation.insert("operationId".to_string(), json!(operation_id));
        operation.insert(
            "summary".to_string(),
            json!(format!("{} {}", self.method, self.path_template)),
        );
        if !parameters.is_empty() {
            operation.insert("parameters".to_string(), Value::Array(parameters));
        }
        if let Some(schema) = self.request_body_schema() {
            let mime = self
                .request_mimes
                .iter()
                .next()
                .cloned()
                .unwrap_or_else(|| "application/json".to_string());
            let mut content = Map::new();
            content.insert(mime, json!({"schema": schema}));
            operation.insert(
                "requestBody".to_string(),
                json!({
                    "required": false,
                    "content": Value::Object(content)
                }),
            );
        }
        operation.insert("responses".to_string(), self.responses_json());
        if !self.security_schemes.is_empty() {
            let mut entry = Map::new();
            for name in self.security_schemes.keys() {
                entry.insert(name.clone(), json!([]));
            }
            operation.insert(
                "security".to_string(),
                Value::Array(vec![Value::Object(entry)]),
            );
        }
        Value::Object(operation)
    }
}

/// Ingest every event currently buffered in the CDP session.
pub fn flush_events(cdp: &mut CdpSession, recorder: &mut NetworkRecorder) -> usize {
    let events = cdp.drain_events();
    let count = events.len();
    if !events.is_empty() {
        recorder.ingest_events(&events);
    }
    count
}

/// Pump CDP events until the network goes idle or the window closes.
pub async fn pump_events(
    cdp: &mut CdpSession,
    recorder: &mut NetworkRecorder,
    idle_ms: u64,
    max_ms: u64,
) -> Value {
    let idle = Duration::from_millis(idle_ms.max(1));
    let max = Duration::from_millis(max_ms.max(1));
    let started = Instant::now();
    let mut last_event = Instant::now();
    let mut pumps = 0u64;
    let mut probe_errors = 0u64;
    let before_events = recorder.events_ingested;
    loop {
        let before = recorder.events_ingested;
        if cdp.evaluate("1", false).await.is_err() {
            probe_errors = probe_errors.saturating_add(1);
        }
        let events = cdp.drain_events();
        if !events.is_empty() {
            recorder.ingest_events(&events);
        }
        if recorder.events_ingested > before {
            last_event = Instant::now();
        }
        pumps = pumps.saturating_add(1);
        if started.elapsed() >= max {
            break;
        }
        if last_event.elapsed() >= idle {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    json!({
        "pumps": pumps,
        "events_ingested": recorder.events_ingested.saturating_sub(before_events),
        "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
        "idle_ms": idle_ms,
        "max_ms": max_ms,
        "probe_errors": probe_errors
    })
}

/// Fetch and redact response bodies for completed exchanges.
pub async fn capture_response_bodies(
    cdp: &mut CdpSession,
    recorder: &mut NetworkRecorder,
    max_body_bytes: usize,
) -> Value {
    let indices: Vec<usize> = recorder
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            entry.body.is_none() && entry.finished_timestamp.is_some() && !entry.failed
        })
        .map(|(index, _)| index)
        .collect();
    let mut fetched = 0u64;
    let mut failed = 0u64;
    let max_body_bytes = max_body_bytes.max(1);
    for index in indices {
        let (request_id, mime) = {
            let entry = &recorder.entries[index];
            let mime = entry
                .response
                .as_ref()
                .and_then(|response| response.mime_type.clone())
                .or_else(|| header_value(&effective_response_headers(entry), "content-type"));
            (entry.request_id.clone(), mime)
        };
        match cdp
            .call("Network.getResponseBody", json!({"requestId": request_id}))
            .await
        {
            Ok(result) => {
                let raw = result
                    .get("body")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let base64_encoded = result
                    .get("base64Encoded")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let (text, truncated) = if base64_encoded {
                    let limit = max_body_bytes.saturating_mul(4).saturating_div(3).max(4);
                    let limit = (limit / 4) * 4;
                    if raw.len() > limit {
                        (truncate_string(&raw, limit), true)
                    } else {
                        (raw.clone(), false)
                    }
                } else {
                    let redacted = redact_body(&raw, mime.as_deref());
                    if redacted.len() > max_body_bytes {
                        (truncate_string(&redacted, max_body_bytes), true)
                    } else {
                        (redacted, false)
                    }
                };
                let size = raw.len() as u64;
                if let Some(entry) = recorder.entries.get_mut(index) {
                    entry.body = Some(CapturedBody {
                        text: Some(text),
                        base64_encoded,
                        size: Some(size),
                        mime_type: mime,
                        truncated,
                        error: None,
                    });
                }
                fetched = fetched.saturating_add(1);
            }
            Err(error) => {
                if let Some(entry) = recorder.entries.get_mut(index) {
                    entry.body = Some(CapturedBody {
                        text: None,
                        base64_encoded: false,
                        size: None,
                        mime_type: mime,
                        truncated: false,
                        error: Some(error.to_string()),
                    });
                }
                failed = failed.saturating_add(1);
            }
        }
    }
    json!({
        "enabled": true,
        "max_body_bytes": max_body_bytes,
        "total_entries": recorder.entries.len(),
        "fetched": fetched,
        "failed": failed
    })
}

/// Write requested network artifacts under `output_dir`.
pub async fn write_network_artifacts(
    output_dir: &str,
    har: Option<&Value>,
    api: Option<&Value>,
    openapi: Option<&Value>,
) -> ToolResult<Value> {
    if output_dir.trim().is_empty() {
        return Err(UcMcpError::InvalidArgument(
            "output_dir must not be empty".to_string(),
        ));
    }
    let directory = Path::new(output_dir);
    tokio::fs::create_dir_all(directory)
        .await
        .map_err(|source| UcMcpError::io_at(directory, source))?;
    let mut artifacts = Map::new();
    for (name, filename, value) in [
        ("har_path", "har.json", har),
        ("api_path", "api.json", api),
        ("openapi_path", "openapi.json", openapi),
    ] {
        let Some(value) = value else {
            continue;
        };
        let path = directory.join(filename);
        let serialized = serde_json::to_string_pretty(value)?;
        tokio::fs::write(&path, serialized)
            .await
            .map_err(|source| UcMcpError::io_at(&path, source))?;
        artifacts.insert(name.to_string(), json!(path.display().to_string()));
    }
    Ok(Value::Object(artifacts))
}

fn parse_headers(value: Option<&Value>) -> Vec<HeaderPair> {
    let Some(Value::Object(map)) = value else {
        return Vec::new();
    };
    map.iter()
        .map(|(name, value)| HeaderPair {
            name: name.clone(),
            value: value_to_string(value),
        })
        .collect()
}

fn value_to_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn parse_response(value: &Value) -> NetworkResponse {
    NetworkResponse {
        status: value
            .get("status")
            .and_then(Value::as_u64)
            .map(|value| value as u16),
        status_text: value
            .get("statusText")
            .and_then(Value::as_str)
            .map(str::to_string),
        headers: parse_headers(value.get("headers")),
        mime_type: value
            .get("mimeType")
            .and_then(Value::as_str)
            .map(str::to_string),
        remote_ip: value
            .get("remoteIPAddress")
            .and_then(Value::as_str)
            .map(str::to_string),
        protocol: value
            .get("protocol")
            .and_then(Value::as_str)
            .map(str::to_string),
        timing: value.get("timing").cloned(),
        connection_id: value.get("connectionId").and_then(|connection| {
            connection
                .as_str()
                .map(str::to_string)
                .or_else(|| connection.as_f64().map(|number| number.to_string()))
        }),
    }
}

fn extract_post_data(request: &Value) -> Option<String> {
    if let Some(text) = request.get("postData").and_then(Value::as_str) {
        return Some(text.to_string());
    }
    let entries = request.get("postDataEntries").and_then(Value::as_array)?;
    let mut bytes = Vec::new();
    for entry in entries {
        if let Some(encoded) = entry.get("bytes").and_then(Value::as_str) {
            if let Some(decoded) = decode_base64(encoded) {
                bytes.extend(decoded);
            }
        }
    }
    if bytes.is_empty() {
        None
    } else {
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(input.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in input.bytes() {
        if byte == b'=' {
            break;
        }
        if byte.is_ascii_whitespace() {
            continue;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push((buffer >> bits) as u8);
            buffer &= if bits == 0 { 0 } else { (1 << bits) - 1 };
        }
    }
    Some(output)
}

fn merge_headers(base: &[HeaderPair], extra: &[HeaderPair]) -> Vec<HeaderPair> {
    let mut merged = base.to_vec();
    for header in extra {
        if let Some(existing) = merged
            .iter_mut()
            .find(|candidate| candidate.name.eq_ignore_ascii_case(&header.name))
        {
            existing.value = header.value.clone();
        } else {
            merged.push(header.clone());
        }
    }
    merged
}

fn effective_request_headers(entry: &NetworkEntry) -> Vec<HeaderPair> {
    merge_headers(&entry.request.headers, &entry.request.extra_headers)
}

fn effective_response_headers(entry: &NetworkEntry) -> Vec<HeaderPair> {
    let base = entry
        .response
        .as_ref()
        .map(|response| response.headers.as_slice())
        .unwrap_or(&[]);
    merge_headers(base, &entry.response_extra_headers)
}

fn header_value(headers: &[HeaderPair], name: &str) -> Option<String> {
    headers
        .iter()
        .rev()
        .find(|header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value.clone())
}

fn response_status(entry: &NetworkEntry) -> u16 {
    entry
        .response_extra_status
        .or_else(|| entry.response.as_ref().and_then(|response| response.status))
        .unwrap_or(0)
}

fn is_auth_header(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "x-api-key"
            | "api-key"
            | "x-auth-token"
            | "x-access-token"
    )
}

fn security_schemes_for_header(name: &str, value: &str) -> Vec<(String, Value)> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "authorization" => {
            let trimmed = value.trim();
            if trimmed.to_ascii_lowercase().starts_with("bearer ") {
                vec![(
                    "bearerAuth".to_string(),
                    json!({"type": "http", "scheme": "bearer"}),
                )]
            } else if trimmed.to_ascii_lowercase().starts_with("basic ") {
                vec![(
                    "basicAuth".to_string(),
                    json!({"type": "http", "scheme": "basic"}),
                )]
            } else {
                vec![(
                    "authorizationHeader".to_string(),
                    json!({"type": "apiKey", "in": "header", "name": name}),
                )]
            }
        }
        "cookie" => vec![(
            "cookieAuth".to_string(),
            json!({"type": "apiKey", "in": "cookie", "name": "session"}),
        )],
        "x-api-key" | "api-key" => vec![(
            "apiKeyAuth".to_string(),
            json!({"type": "apiKey", "in": "header", "name": name}),
        )],
        "x-auth-token" | "x-access-token" => vec![(
            "xAuthToken".to_string(),
            json!({"type": "apiKey", "in": "header", "name": name}),
        )],
        _ => Vec::new(),
    }
}

fn normalize_key(name: &str) -> String {
    let chars: Vec<char> = name.trim().chars().collect();
    let mut output = String::new();
    for (index, ch) in chars.iter().copied().enumerate() {
        if ch.is_ascii_alphanumeric() {
            if ch.is_ascii_uppercase() && index > 0 && !output.ends_with('_') {
                let previous = chars[index - 1];
                let next = chars.get(index + 1).copied();
                let camel_boundary = (previous.is_ascii_lowercase() || previous.is_ascii_digit())
                    && next.is_some_and(|value| value.is_ascii_lowercase());
                if camel_boundary {
                    output.push('_');
                }
            }
            output.push(ch.to_ascii_lowercase());
        } else if !output.ends_with('_') {
            output.push('_');
        }
    }
    output.trim_matches('_').to_string()
}

fn is_sensitive_key(name: &str) -> bool {
    let normalized = normalize_key(name);
    if normalized.is_empty() {
        return false;
    }
    const EXACT: &[&str] = &[
        "authorization",
        "proxy_authorization",
        "cookie",
        "set_cookie",
        "x_api_key",
        "api_key",
        "apikey",
        "x_auth_token",
        "auth_token",
        "access_token",
        "refresh_token",
        "id_token",
        "token",
        "x_csrf_token",
        "csrf_token",
        "xsrf_token",
        "x_xsrf_token",
        "csrf",
        "xsrf",
        "password",
        "passwd",
        "pwd",
        "secret",
        "client_secret",
        "private_key",
        "session",
        "sessionid",
        "session_id",
        "phpsessid",
        "jsessionid",
        "solution",
        "captcha",
        "recaptcha",
        "hcaptcha",
        "turnstile",
        "otp",
        "mfa",
        "code",
        "state",
        "signature",
        "sig",
        "key",
        "secret_key",
        "access_key",
        "secret_access_key",
        "bearer",
        "jwt",
        "credential",
        "credentials",
        "pin",
    ];
    if EXACT.contains(&normalized.as_str()) {
        return true;
    }
    normalized.ends_with("_token")
        || normalized.ends_with("_secret")
        || normalized.ends_with("_password")
        || normalized.ends_with("_passwd")
        || normalized.ends_with("_api_key")
        || normalized.ends_with("_apikey")
        || normalized.ends_with("_private_key")
        || normalized.ends_with("_session_id")
        || normalized.ends_with("_csrf")
        || normalized.ends_with("_xsrf")
        || normalized.contains("authorization")
        || normalized.contains("cookie")
        || normalized.contains("password")
        || normalized.contains("passwd")
        || normalized.contains("secret")
        || normalized.contains("captcha")
        || normalized.contains("csrf")
        || normalized.contains("xsrf")
        || normalized.contains("session")
}

fn redact_header_value(name: &str, value: &str) -> String {
    if is_sensitive_key(name) {
        "<REDACTED>".to_string()
    } else if value.contains("://") || (value.starts_with('/') && value.contains('?')) {
        redacted_url(value)
    } else {
        redact_bearer_tokens(&redact_text(value))
    }
}

fn har_headers(headers: &[HeaderPair]) -> Vec<Value> {
    headers
        .iter()
        .filter(|header| !header.name.starts_with(':'))
        .map(|header| {
            json!({
                "name": header.name,
                "value": redact_header_value(&header.name, &header.value)
            })
        })
        .collect()
}

fn pseudo_headers(headers: &[HeaderPair]) -> Option<Value> {
    let pseudo: Map<String, Value> = headers
        .iter()
        .filter(|header| header.name.starts_with(':'))
        .map(|header| {
            (
                header.name.clone(),
                json!(redact_header_value(&header.name, &header.value)),
            )
        })
        .collect();
    if pseudo.is_empty() {
        None
    } else {
        Some(Value::Object(pseudo))
    }
}

fn parse_request_cookies(headers: &[HeaderPair]) -> Vec<Value> {
    let mut cookies = Vec::new();
    for header in headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("cookie"))
    {
        for part in header.value.split(';') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let name = part.split_once('=').map(|(name, _)| name).unwrap_or(part);
            let name = name.trim();
            if !name.is_empty() {
                cookies.push(json!({"name": name, "value": "<REDACTED>"}));
            }
        }
    }
    cookies
}

fn parse_response_cookies(headers: &[HeaderPair]) -> Vec<Value> {
    let mut cookies = Vec::new();
    for header in headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("set-cookie"))
    {
        for line in header.value.split('\n') {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split(';');
            let first = parts.next().unwrap_or_default().trim();
            let name = first.split_once('=').map(|(name, _)| name).unwrap_or(first);
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let mut cookie = Map::new();
            cookie.insert("name".to_string(), json!(name));
            cookie.insert("value".to_string(), json!("<REDACTED>"));
            for attribute in parts {
                let attribute = attribute.trim();
                if attribute.is_empty() {
                    continue;
                }
                let (key, value) = attribute
                    .split_once('=')
                    .map(|(key, value)| (key.trim(), value.trim()))
                    .unwrap_or((attribute, ""));
                match key.to_ascii_lowercase().as_str() {
                    "path" => {
                        cookie.insert("path".to_string(), json!(value));
                    }
                    "domain" => {
                        cookie.insert("domain".to_string(), json!(value));
                    }
                    "expires" => {
                        cookie.insert("expires".to_string(), json!(value));
                    }
                    "httponly" => {
                        cookie.insert("httpOnly".to_string(), json!(true));
                    }
                    "secure" => {
                        cookie.insert("secure".to_string(), json!(true));
                    }
                    "samesite" => {
                        cookie.insert("sameSite".to_string(), json!(value));
                    }
                    _ => {}
                }
            }
            cookies.push(Value::Object(cookie));
        }
    }
    cookies
}

fn parse_url_parts(url: &str) -> (String, String, String, String, String) {
    let (before_fragment, fragment) = match url.split_once('#') {
        Some((before, fragment)) => (before, fragment.to_string()),
        None => (url, String::new()),
    };
    let (before_query, query) = match before_fragment.split_once('?') {
        Some((before, query)) => (before, query.to_string()),
        None => (before_fragment, String::new()),
    };
    let (origin, path) = if let Some((scheme, rest)) = before_query.split_once("://") {
        let authority_end = rest.find('/').unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        let path = if authority_end < rest.len() {
            rest[authority_end..].to_string()
        } else {
            "/".to_string()
        };
        (format!("{scheme}://{authority}"), path)
    } else {
        (String::new(), before_query.to_string())
    };
    (origin, path, query, fragment, before_query.to_string())
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = hex_value(bytes[index + 1]);
            let low = hex_value(bytes[index + 2]);
            if let (Some(high), Some(low)) = (high, low) {
                output.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        if bytes[index] == b'+' {
            output.push(b' ');
        } else {
            output.push(bytes[index]);
        }
        index += 1;
    }
    String::from_utf8_lossy(&output).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_query_pairs(query: &str) -> Vec<(String, String)> {
    if query.is_empty() {
        return Vec::new();
    }
    query
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (name, value) = part.split_once('=').unwrap_or((part, ""));
            (percent_decode(name), percent_decode(value))
        })
        .collect()
}

fn redact_query_pairs(pairs: &[(String, String)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(name, value)| {
            if is_sensitive_key(name) {
                (name.clone(), "<REDACTED>".to_string())
            } else {
                (name.clone(), redact_text(value))
            }
        })
        .collect()
}

fn redact_query_string(query: &str) -> String {
    if query.is_empty() {
        return String::new();
    }
    query
        .split('&')
        .map(|part| {
            let (raw_name, raw_value) = part.split_once('=').unwrap_or((part, ""));
            let name = percent_decode(raw_name);
            if is_sensitive_key(&name) {
                format!("{raw_name}=<REDACTED>")
            } else if part.contains('=') {
                format!("{raw_name}={}", redact_text(raw_value))
            } else {
                raw_name.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn redacted_url(url: &str) -> String {
    let (origin, path, query, fragment, _) = parse_url_parts(url);
    let mut output = if origin.is_empty() {
        redact_text(&path)
    } else {
        format!("{}{}", redact_text(&origin), redact_text(&path))
    };
    if !query.is_empty() {
        output.push('?');
        output.push_str(&redact_query_string(&query));
    }
    if !fragment.is_empty() {
        output.push('#');
        output.push_str(&redact_text(&fragment));
    }
    output
}

fn redact_json_value(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, entry) in map.iter_mut() {
                if is_sensitive_key(key) {
                    if !entry.is_null() && !entry.is_boolean() {
                        *entry = json!("<REDACTED>");
                    }
                    continue;
                }
                redact_json_value(entry);
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_json_value(item);
            }
        }
        Value::String(text) => {
            let redacted = redact_free_text_secrets(&redact_bearer_tokens(&redact_text(text)));
            if redacted != *text {
                *text = redacted;
            }
        }
        _ => {}
    }
}

/// Redact a request or response body according to its MIME type.
pub fn redact_body(text: &str, mime_type: Option<&str>) -> String {
    let mime = mime_type.unwrap_or("").to_ascii_lowercase();
    let trimmed = text.trim_start();
    if mime.contains("json") || trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(mut value) = serde_json::from_str::<Value>(text) {
            redact_json_value(&mut value);
            return serde_json::to_string(&value).unwrap_or_else(|_| redact_text(text));
        }
    }
    if mime.contains("x-www-form-urlencoded")
        || (!text.contains('{')
            && !text.contains('[')
            && text.contains('=')
            && !text.contains('\n'))
    {
        return redact_form_body(text);
    }
    redact_free_text_secrets(&redact_bearer_tokens(&redact_text(text)))
}

const FREE_TEXT_SENSITIVE_KEYS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "password",
    "passwd",
    "pwd",
    "token",
    "access_token",
    "refresh_token",
    "id_token",
    "auth_token",
    "api_key",
    "apikey",
    "apiKey",
    "secret",
    "client_secret",
    "private_key",
    "session_id",
    "sessionid",
    "phpsessid",
    "jsessionid",
    "solution",
    "captcha",
    "recaptcha",
    "hcaptcha",
    "turnstile",
    "otp",
    "csrf",
    "xsrf",
    "csrf_token",
    "xsrf_token",
    "x-api-key",
    "x-auth-token",
];

fn starts_with_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    haystack.len() >= needle.len()
        && haystack.as_bytes()[..needle.len()].eq_ignore_ascii_case(needle.as_bytes())
}

fn redact_free_text_secrets(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        let boundary =
            index == 0 || !(bytes[index - 1].is_ascii_alphanumeric() || bytes[index - 1] == b'_');
        if boundary {
            let mut matched = None;
            for key in FREE_TEXT_SENSITIVE_KEYS {
                if starts_with_ignore_ascii_case(&text[index..], key) {
                    let end = index + key.len();
                    let next_boundary = end >= bytes.len()
                        || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
                    if next_boundary {
                        matched = Some(end);
                        break;
                    }
                }
            }
            if let Some(key_end) = matched {
                let skip_whitespace = |mut position: usize| {
                    while position < bytes.len() && bytes[position].is_ascii_whitespace() {
                        position += 1;
                    }
                    position
                };
                let mut separator_pos = skip_whitespace(key_end);
                if separator_pos < bytes.len()
                    && matches!(bytes[separator_pos], b'\'' | b'"' | b'`')
                {
                    separator_pos = skip_whitespace(separator_pos + 1);
                }
                if separator_pos < bytes.len()
                    && (bytes[separator_pos] == b':' || bytes[separator_pos] == b'=')
                {
                    let value_start = skip_whitespace(separator_pos + 1);
                    if value_start < bytes.len()
                        && matches!(bytes[value_start], b'\'' | b'"' | b'`')
                    {
                        let quote = bytes[value_start];
                        let content_start = value_start + 1;
                        let mut position = content_start;
                        let mut escaped = false;
                        while position < bytes.len() {
                            if escaped {
                                escaped = false;
                                position += 1;
                                continue;
                            }
                            if bytes[position] == b'\\' {
                                escaped = true;
                                position += 1;
                                continue;
                            }
                            if bytes[position] == quote {
                                break;
                            }
                            position += 1;
                        }
                        if position <= bytes.len() {
                            let content = &text[content_start..position];
                            if !content.is_empty() && content != "<REDACTED>" {
                                output.push_str(&text[cursor..content_start]);
                                output.push_str("<REDACTED>");
                                cursor = position;
                                index = position;
                                continue;
                            }
                        }
                    } else if value_start < bytes.len() {
                        let mut position = value_start;
                        while position < bytes.len() {
                            let byte = bytes[position];
                            if byte.is_ascii_whitespace()
                                || matches!(
                                    byte,
                                    b'&' | b';'
                                        | b','
                                        | b'}'
                                        | b']'
                                        | b')'
                                        | b'<'
                                        | b'>'
                                        | b'\''
                                        | b'"'
                                        | b'`'
                                )
                            {
                                break;
                            }
                            position += 1;
                        }
                        let content = &text[value_start..position];
                        if !content.is_empty()
                            && content != "<REDACTED>"
                            && !content.starts_with('<')
                            && !matches!(content, "null" | "true" | "false" | "undefined")
                        {
                            output.push_str(&text[cursor..value_start]);
                            output.push_str("<REDACTED>");
                            cursor = position;
                            index = position;
                            continue;
                        }
                    }
                }
            }
        }
        index += 1;
    }
    output.push_str(&text[cursor..]);
    output
}

fn redact_bearer_tokens(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0usize;
    while let Some(relative) = lower[cursor..].find("bearer ") {
        let start = cursor + relative;
        let token_start = start + "bearer ".len();
        let token_end = text[token_start..]
            .find(|ch: char| {
                ch.is_whitespace()
                    || matches!(ch, '"' | '\'' | ',' | ';' | '}' | ']' | ')' | '<' | '>')
            })
            .map(|offset| token_start + offset)
            .unwrap_or(text.len());
        output.push_str(&text[cursor..token_start]);
        if token_end > token_start {
            output.push_str("<REDACTED>");
            cursor = token_end;
        } else {
            cursor = token_start;
        }
    }
    output.push_str(&text[cursor..]);
    output
}

fn redact_form_body(text: &str) -> String {
    text.split('&')
        .map(|part| {
            let (raw_name, raw_value) = part.split_once('=').unwrap_or((part, ""));
            let name = percent_decode(raw_name);
            if is_sensitive_key(&name) {
                format!("{raw_name}=<REDACTED>")
            } else if part.contains('=') {
                format!("{raw_name}={}", redact_text(raw_value))
            } else {
                raw_name.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn form_params(text: &str) -> Vec<Value> {
    parse_query_pairs(text)
        .into_iter()
        .map(|(name, value)| {
            let value = if is_sensitive_key(&name) {
                "<REDACTED>".to_string()
            } else {
                redact_text(&value)
            };
            json!({"name": name, "value": value})
        })
        .collect()
}

fn infer_string_schema(value: &str) -> Value {
    if value == "<REDACTED>" {
        return json!({"type": "string"});
    }
    if value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false") {
        return json!({"type": "boolean"});
    }
    if value.parse::<i64>().is_ok() {
        return json!({"type": "integer"});
    }
    if value.parse::<f64>().is_ok() && !value.trim().is_empty() {
        return json!({"type": "number"});
    }
    if is_uuid(value) {
        return json!({"type": "string", "format": "uuid"});
    }
    json!({"type": "string"})
}

fn is_uuid(value: &str) -> bool {
    if value.len() != 36 {
        return false;
    }
    let bytes = value.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 8 | 13 | 18 | 23) {
            if *byte != b'-' {
                return false;
            }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn infer_body_schema(text: &str, mime: &str) -> Value {
    let lower = mime.to_ascii_lowercase();
    let trimmed = text.trim_start();
    if lower.contains("json") || trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(value) = serde_json::from_str::<Value>(text) {
            return infer_schema(&value);
        }
    }
    if lower.contains("x-www-form-urlencoded") {
        let pairs = parse_query_pairs(text);
        let mut properties = Map::new();
        let mut required = Vec::new();
        for (name, value) in pairs {
            properties.insert(name.clone(), infer_string_schema(&value));
            required.push(name);
        }
        let mut schema = Map::new();
        schema.insert("type".to_string(), json!("object"));
        schema.insert("properties".to_string(), Value::Object(properties));
        if !required.is_empty() {
            schema.insert("required".to_string(), json!(required));
        }
        return Value::Object(schema);
    }
    if lower.contains("xml") {
        return json!({"type": "string", "format": "xml"});
    }
    json!({"type": "string"})
}

fn infer_schema(value: &Value) -> Value {
    match value {
        Value::Null => json!({"type": "null"}),
        Value::Bool(_) => json!({"type": "boolean"}),
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                json!({"type": "integer"})
            } else {
                json!({"type": "number"})
            }
        }
        Value::String(text) => infer_string_schema(text),
        Value::Array(items) => {
            let items_schema = if items.is_empty() {
                json!({})
            } else {
                let mut merged = infer_schema(&items[0]);
                for item in items.iter().skip(1).take(49) {
                    merged = merge_schemas(&merged, &infer_schema(item));
                }
                merged
            };
            json!({"type": "array", "items": items_schema})
        }
        Value::Object(map) => {
            let mut properties = Map::new();
            let mut required = Vec::new();
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                properties.insert(key.clone(), infer_schema(&map[key]));
                required.push(key.clone());
            }
            let mut schema = Map::new();
            schema.insert("type".to_string(), json!("object"));
            schema.insert("properties".to_string(), Value::Object(properties));
            if !required.is_empty() {
                schema.insert("required".to_string(), json!(required));
            }
            Value::Object(schema)
        }
    }
}

fn merge_all_schemas(schemas: &[Value]) -> Value {
    let Some((first, rest)) = schemas.split_first() else {
        return json!({});
    };
    let mut merged = first.clone();
    for schema in rest {
        merged = merge_schemas(&merged, schema);
    }
    merged
}

fn merge_schemas(left: &Value, right: &Value) -> Value {
    if left == right {
        return left.clone();
    }
    let left_type = left.get("type").and_then(Value::as_str);
    let right_type = right.get("type").and_then(Value::as_str);
    if left_type == Some("object") && right_type == Some("object") {
        let left_props = left.get("properties").and_then(Value::as_object);
        let right_props = right.get("properties").and_then(Value::as_object);
        let mut properties = Map::new();
        if let Some(props) = left_props {
            for (key, value) in props {
                properties.insert(key.clone(), value.clone());
            }
        }
        if let Some(props) = right_props {
            for (key, value) in props {
                let merged = properties
                    .get(key)
                    .map(|existing| merge_schemas(existing, value))
                    .unwrap_or_else(|| value.clone());
                properties.insert(key.clone(), merged);
            }
        }
        let mut required: BTreeSet<String> = BTreeSet::new();
        let left_required: BTreeSet<String> = left
            .get("required")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let right_required: BTreeSet<String> = right
            .get("required")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        required.extend(left_required.intersection(&right_required).cloned());
        let mut schema = Map::new();
        schema.insert("type".to_string(), json!("object"));
        schema.insert("properties".to_string(), Value::Object(properties));
        if !required.is_empty() {
            schema.insert(
                "required".to_string(),
                json!(required.into_iter().collect::<Vec<_>>()),
            );
        }
        return Value::Object(schema);
    }
    if left_type == Some("array") && right_type == Some("array") {
        let left_items = left.get("items").cloned().unwrap_or_else(|| json!({}));
        let right_items = right.get("items").cloned().unwrap_or_else(|| json!({}));
        return json!({
            "type": "array",
            "items": merge_schemas(&left_items, &right_items)
        });
    }
    if matches!(
        (left_type, right_type),
        (Some("integer"), Some("number")) | (Some("number"), Some("integer"))
    ) {
        return json!({"type": "number"});
    }
    if left_type == Some("null") {
        return right.clone();
    }
    if right_type == Some("null") {
        return left.clone();
    }
    json!({"anyOf": [left, right]})
}

fn graphql_operation(body: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(body).ok()?;
    let object = value.as_object()?;
    let query = object.get("query").and_then(Value::as_str)?;
    let operation_name = object
        .get("operationName")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let query = redact_body(query, Some("text/plain"));
    let query = if query.len() > 8_000 {
        truncate_string(&query, 8_000)
    } else {
        query
    };
    Some(json!({
        "operation_name": operation_name,
        "query": query,
        "variables": object.get("variables").cloned().map(|mut variables| {
            redact_json_value(&mut variables);
            variables
        }).unwrap_or(Value::Null)
    }))
}

fn is_api_candidate(entry: &NetworkEntry) -> bool {
    let resource_type = entry.resource_type.as_deref().unwrap_or("");
    let method = entry.request.method.as_str();
    let (_, path, _, _, _) = parse_url_parts(&entry.request.url);
    let response_headers = effective_response_headers(entry);
    let mime = entry
        .response
        .as_ref()
        .and_then(|response| response.mime_type.clone())
        .or_else(|| header_value(&response_headers, "content-type"))
        .unwrap_or_default()
        .to_ascii_lowercase();
    let path_lower = path.to_ascii_lowercase();
    matches!(resource_type, "XHR" | "Fetch" | "EventSource" | "WebSocket")
        || method != "GET"
        || mime.contains("json")
        || mime.contains("graphql")
        || mime.contains("xml")
        || path_lower.contains("/api")
        || path_lower.contains("/graphql")
        || path_lower.contains("/v1")
        || path_lower.contains("/v2")
        || path_lower.contains("/v3")
}

fn path_template(path: &str) -> String {
    if path.is_empty() {
        return "/".to_string();
    }
    let mut parameter_index = 0usize;
    let mut segments = Vec::new();
    for segment in path.split('/') {
        if segment.is_empty() {
            segments.push(String::new());
            continue;
        }
        if is_dynamic_segment(segment) {
            parameter_index += 1;
            let name = if parameter_index == 1 {
                "id".to_string()
            } else {
                format!("id_{parameter_index}")
            };
            segments.push(format!("{{{name}}}"));
        } else {
            segments.push(segment.to_string());
        }
    }
    let mut template = segments.join("/");
    if !template.starts_with('/') {
        template.insert(0, '/');
    }
    template
}

fn is_dynamic_segment(segment: &str) -> bool {
    if segment.chars().all(|ch| ch.is_ascii_digit()) {
        return true;
    }
    if is_uuid(segment) {
        return true;
    }
    if segment.len() >= 8
        && segment.len() <= 64
        && segment.chars().all(|ch| ch.is_ascii_hexdigit())
        && segment.chars().any(|ch| ch.is_ascii_digit())
    {
        return true;
    }
    false
}

fn sanitize_operation_id(path: &str) -> String {
    let mut output = String::new();
    for segment in path.split('/') {
        if segment.is_empty() {
            continue;
        }
        let cleaned = if segment.starts_with('{') && segment.ends_with('}') && segment.len() > 2 {
            format!("By{}", capitalize(&segment[1..segment.len() - 1]))
        } else {
            capitalize(segment)
        };
        output.push_str(&cleaned);
    }
    if output.is_empty() {
        "Root".to_string()
    } else {
        output
    }
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn status_description(status: &str) -> String {
    match status {
        "200" => "OK".to_string(),
        "201" => "Created".to_string(),
        "202" => "Accepted".to_string(),
        "204" => "No Content".to_string(),
        "301" => "Moved Permanently".to_string(),
        "302" => "Found".to_string(),
        "304" => "Not Modified".to_string(),
        "400" => "Bad Request".to_string(),
        "401" => "Unauthorized".to_string(),
        "403" => "Forbidden".to_string(),
        "404" => "Not Found".to_string(),
        "409" => "Conflict".to_string(),
        "422" => "Unprocessable Content".to_string(),
        "429" => "Too Many Requests".to_string(),
        "500" => "Internal Server Error".to_string(),
        "502" => "Bad Gateway".to_string(),
        "503" => "Service Unavailable".to_string(),
        other => format!("HTTP {other}"),
    }
}

fn format_time(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn wall_time_to_datetime(seconds: f64) -> Option<DateTime<Utc>> {
    if !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    let whole = seconds.trunc() as i64;
    let nanos = ((seconds.fract() * 1_000_000_000.0).round() as u32).min(999_999_999);
    DateTime::<Utc>::from_timestamp(whole, nanos)
}

fn har_started_datetime(entry: &NetworkEntry, base_monotonic: f64, base_wall: f64) -> String {
    let wall = entry
        .wall_time
        .or(Some(base_wall + (entry.started_timestamp - base_monotonic)));
    wall.and_then(wall_time_to_datetime)
        .map(format_time)
        .unwrap_or_else(|| format_time(Utc::now()))
}

fn entry_time_ms(entry: &NetworkEntry) -> f64 {
    match entry.finished_timestamp {
        Some(finished) if finished >= entry.started_timestamp => {
            (finished - entry.started_timestamp) * 1000.0
        }
        _ => 0.0,
    }
}

fn har_timings(entry: &NetworkEntry) -> Value {
    let total = entry_time_ms(entry);
    let mut dns = -1.0;
    let mut connect = -1.0;
    let mut ssl = -1.0;
    let mut send = 0.0;
    let mut wait = total;
    let mut receive = 0.0;
    if let Some(timing) = entry
        .response
        .as_ref()
        .and_then(|response| response.timing.as_ref())
    {
        let get = |key: &str| timing.get(key).and_then(Value::as_f64);
        if let (Some(start), Some(end)) = (get("dnsStart"), get("dnsEnd")) {
            if start >= 0.0 && end >= start {
                dns = end - start;
            }
        }
        if let (Some(start), Some(end)) = (get("connectStart"), get("connectEnd")) {
            if start >= 0.0 && end >= start {
                connect = end - start;
            }
        }
        if let (Some(start), Some(end)) = (get("sslStart"), get("sslEnd")) {
            if start >= 0.0 && end >= start {
                ssl = end - start;
            }
        }
        let send_start = get("sendStart").unwrap_or(0.0);
        let send_end = get("sendEnd").unwrap_or(send_start);
        if send_end >= send_start && send_end >= 0.0 {
            send = (send_end - send_start).max(0.0);
        }
        let receive_start = get("receiveHeadersStart")
            .unwrap_or_else(|| get("receiveHeadersEnd").unwrap_or(send_end));
        let receive_end = get("receiveHeadersEnd").unwrap_or(receive_start);
        wait = (receive_start - send_end).max(0.0);
        if total > receive_end {
            receive = (total - receive_end).max(0.0);
        }
    }
    json!({
        "blocked": -1,
        "dns": dns,
        "connect": connect,
        "send": send,
        "wait": wait,
        "receive": receive,
        "ssl": ssl
    })
}

fn har_entry(
    entry: &NetworkEntry,
    page_id: &str,
    base_monotonic: f64,
    base_wall: f64,
    include_bodies: bool,
) -> Value {
    let request_headers = effective_request_headers(entry);
    let response_headers = effective_response_headers(entry);
    let query_pairs =
        redact_query_pairs(&parse_query_pairs(&parse_url_parts(&entry.request.url).2));
    let query_json: Vec<Value> = query_pairs
        .iter()
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect();
    let mut request = Map::new();
    request.insert("method".to_string(), json!(entry.request.method));
    request.insert("url".to_string(), json!(redacted_url(&entry.request.url)));
    request.insert(
        "httpVersion".to_string(),
        json!(entry
            .response
            .as_ref()
            .and_then(|response| response.protocol.clone())
            .unwrap_or_else(|| "HTTP/1.1".to_string())),
    );
    request.insert(
        "cookies".to_string(),
        Value::Array(parse_request_cookies(&request_headers)),
    );
    request.insert(
        "headers".to_string(),
        Value::Array(har_headers(&request_headers)),
    );
    if let Some(pseudo) = pseudo_headers(&request_headers) {
        request.insert("_pseudoHeaders".to_string(), pseudo);
    }
    request.insert("queryString".to_string(), Value::Array(query_json));
    if let Some(post_data) = &entry.request.post_data {
        let mime = header_value(&request_headers, "content-type").unwrap_or_default();
        let redacted = redact_body(post_data, Some(&mime));
        let mut post = Map::new();
        post.insert("mimeType".to_string(), json!(mime));
        post.insert("text".to_string(), json!(redacted));
        if mime.to_ascii_lowercase().contains("x-www-form-urlencoded") {
            let params = form_params(post_data);
            if !params.is_empty() {
                post.insert("params".to_string(), Value::Array(params));
            }
        }
        request.insert("postData".to_string(), Value::Object(post));
    }
    request.insert("headersSize".to_string(), json!(-1));
    request.insert(
        "bodySize".to_string(),
        json!(entry
            .request
            .post_data
            .as_ref()
            .map(|text| text.len() as i64)
            .unwrap_or(-1)),
    );

    let status = response_status(entry);
    let status_text = entry
        .response
        .as_ref()
        .and_then(|response| response.status_text.clone())
        .unwrap_or_default();
    let mime = entry
        .response
        .as_ref()
        .and_then(|response| response.mime_type.clone())
        .or_else(|| header_value(&response_headers, "content-type"))
        .unwrap_or_default();
    let body_size = entry
        .encoded_data_length
        .map(|value| value as i64)
        .or_else(|| {
            entry
                .body
                .as_ref()
                .and_then(|body| body.text.as_ref().map(|text| text.len() as i64))
        })
        .unwrap_or(-1);
    let mut content = Map::new();
    content.insert("size".to_string(), json!(body_size));
    content.insert("mimeType".to_string(), json!(mime));
    if include_bodies {
        if let Some(body) = &entry.body {
            if let Some(text) = &body.text {
                content.insert("text".to_string(), json!(text));
                if body.base64_encoded {
                    content.insert("encoding".to_string(), json!("base64"));
                }
            }
            if body.truncated {
                content.insert("_truncated".to_string(), json!(true));
            }
            if let Some(error) = &body.error {
                content.insert("_error".to_string(), json!(error));
            }
        }
    }
    if entry.failed {
        content.insert(
            "_error".to_string(),
            json!(entry
                .failure_reason
                .clone()
                .unwrap_or_else(|| "request failed".to_string())),
        );
    }
    let mut response = Map::new();
    response.insert("status".to_string(), json!(status));
    response.insert("statusText".to_string(), json!(status_text));
    response.insert(
        "httpVersion".to_string(),
        json!(entry
            .response
            .as_ref()
            .and_then(|response| response.protocol.clone())
            .unwrap_or_else(|| "HTTP/1.1".to_string())),
    );
    response.insert(
        "cookies".to_string(),
        Value::Array(parse_response_cookies(&response_headers)),
    );
    response.insert(
        "headers".to_string(),
        Value::Array(har_headers(&response_headers)),
    );
    if let Some(pseudo) = pseudo_headers(&response_headers) {
        response.insert("_pseudoHeaders".to_string(), pseudo);
    }
    response.insert("content".to_string(), Value::Object(content));
    response.insert(
        "redirectURL".to_string(),
        json!(header_value(&response_headers, "location")
            .map(|location| redacted_url(&location))
            .unwrap_or_default()),
    );
    response.insert("headersSize".to_string(), json!(-1));
    response.insert("bodySize".to_string(), json!(body_size));
    if entry.failed {
        response.insert("_error".to_string(), json!(entry.failure_reason));
    }

    let mut har = Map::new();
    har.insert(
        "startedDateTime".to_string(),
        json!(har_started_datetime(entry, base_monotonic, base_wall)),
    );
    har.insert("time".to_string(), json!(entry_time_ms(entry)));
    har.insert("request".to_string(), Value::Object(request));
    har.insert("response".to_string(), Value::Object(response));
    har.insert("cache".to_string(), json!({}));
    har.insert("timings".to_string(), har_timings(entry));
    if let Some(ip) = entry
        .response
        .as_ref()
        .and_then(|response| response.remote_ip.clone())
    {
        har.insert("serverIPAddress".to_string(), json!(ip));
    }
    if let Some(connection) = entry
        .response
        .as_ref()
        .and_then(|response| response.connection_id.clone())
    {
        har.insert("connection".to_string(), json!(connection));
    }
    har.insert("pageref".to_string(), json!(page_id));
    if let Some(resource_type) = &entry.resource_type {
        har.insert("_resourceType".to_string(), json!(resource_type));
    }
    har.insert("_requestId".to_string(), json!(entry.request_id));
    if entry.canceled {
        har.insert("_canceled".to_string(), json!(true));
    }
    if let Some(blocked) = &entry.blocked_reason {
        har.insert("_blockedReason".to_string(), json!(blocked));
    }
    Value::Object(har)
}

fn truncate_string(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_string()
}

fn truncate_owned(value: String, max_bytes: usize) -> (String, bool) {
    if value.len() <= max_bytes {
        return (value, false);
    }
    (truncate_string(&value, max_bytes), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(method: &str, params: Value) -> Value {
        json!({"method": method, "params": params})
    }

    fn sample_exchange() -> Vec<Value> {
        vec![
            event(
                "Network.requestWillBeSent",
                json!({
                    "requestId": "req-1",
                    "timestamp": 100.0,
                    "wallTime": 1_700_000_000.0,
                    "type": "XHR",
                    "initiator": {"type": "script"},
                    "request": {
                        "url": "https://api.example.com/v1/users/123?limit=10&token=secret-token",
                        "method": "POST",
                        "headers": {
                            "Authorization": "Bearer secret-bearer",
                            "Cookie": "session=secret-cookie; theme=dark",
                            "Content-Type": "application/json"
                        },
                        "postData": "{\"name\":\"Ada\",\"password\":\"secret-password\",\"age\":36}",
                        "hasPostData": true
                    }
                }),
            ),
            event(
                "Network.requestWillBeSentExtraInfo",
                json!({
                    "requestId": "req-1",
                    "headers": {
                        "authorization": "Bearer secret-bearer",
                        "cookie": "session=secret-cookie; theme=dark",
                        "x-trace": "trace-1"
                    }
                }),
            ),
            event(
                "Network.responseReceived",
                json!({
                    "requestId": "req-1",
                    "type": "XHR",
                    "response": {
                        "status": 200,
                        "statusText": "OK",
                        "mimeType": "application/json",
                        "protocol": "h2",
                        "remoteIPAddress": "203.0.113.10",
                        "connectionId": 7,
                        "headers": {
                            "Content-Type": "application/json",
                            "Set-Cookie": "sid=secret-set-cookie; Path=/; HttpOnly; Secure; SameSite=Lax"
                        },
                        "timing": {
                            "requestTime": 100.0,
                            "dnsStart": 0.0,
                            "dnsEnd": 2.0,
                            "connectStart": 2.0,
                            "connectEnd": 8.0,
                            "sslStart": 3.0,
                            "sslEnd": 8.0,
                            "sendStart": 8.0,
                            "sendEnd": 10.0,
                            "receiveHeadersStart": 20.0,
                            "receiveHeadersEnd": 30.0
                        }
                    }
                }),
            ),
            event(
                "Network.responseReceivedExtraInfo",
                json!({
                    "requestId": "req-1",
                    "statusCode": 200,
                    "headers": {
                        "content-type": "application/json",
                        "set-cookie": "sid=secret-set-cookie; Path=/; HttpOnly; Secure; SameSite=Lax"
                    }
                }),
            ),
            event(
                "Network.dataReceived",
                json!({"requestId": "req-1", "dataLength": 64}),
            ),
            event(
                "Network.loadingFinished",
                json!({"requestId": "req-1", "timestamp": 100.05, "encodedDataLength": 128}),
            ),
        ]
    }

    #[test]
    fn har_12_capture_records_timings_headers_cookies_and_redacts_secrets() {
        let mut recorder = NetworkRecorder::new();
        recorder.ingest_events(&sample_exchange());
        assert_eq!(recorder.entry_count(), 1);
        recorder.entries[0].body = Some(CapturedBody {
            text: Some(
                serde_json::to_string(&{
                    let mut value: Value = serde_json::from_str(
                        r#"{"id":123,"name":"Ada","access_token":"secret-response-token"}"#,
                    )
                    .unwrap();
                    redact_json_value(&mut value);
                    value
                })
                .unwrap(),
            ),
            base64_encoded: false,
            size: Some(80),
            mime_type: Some("application/json".to_string()),
            truncated: false,
            error: None,
        });
        let har = recorder.to_har("Example", true);
        let rendered = har.to_string();
        assert_eq!(har["log"]["version"], "1.2");
        assert_eq!(har["log"]["creator"]["name"], "uc-mcp");
        assert_eq!(har["log"]["pages"][0]["title"], "Example");
        let entries = har["log"]["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry["request"]["method"], "POST");
        assert!(entry["request"]["url"]
            .as_str()
            .unwrap()
            .contains("limit=10"));
        assert!(entry["request"]["url"]
            .as_str()
            .unwrap()
            .contains("token=<REDACTED>"));
        assert_eq!(entry["response"]["status"], 200);
        assert_eq!(entry["response"]["statusText"], "OK");
        assert_eq!(entry["response"]["httpVersion"], "h2");
        assert_eq!(entry["serverIPAddress"], "203.0.113.10");
        assert_eq!(entry["connection"], "7");
        assert_eq!(entry["response"]["content"]["mimeType"], "application/json");
        assert!(entry["response"]["content"]["text"]
            .as_str()
            .unwrap()
            .contains("<REDACTED>"));
        assert!((entry["time"].as_f64().unwrap() - 50.0).abs() < 0.001);
        assert_eq!(entry["timings"]["dns"], 2.0);
        assert_eq!(entry["timings"]["connect"], 6.0);
        assert_eq!(entry["timings"]["ssl"], 5.0);
        assert_eq!(entry["timings"]["send"], 2.0);
        assert_eq!(entry["timings"]["wait"], 10.0);
        assert!((entry["timings"]["receive"].as_f64().unwrap() - 20.0).abs() < 0.001);
        assert!(entry["request"]["headers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|header| header["name"] == "Authorization" && header["value"] == "<REDACTED>"));
        assert!(entry["request"]["headers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|header| header["name"] == "Cookie" && header["value"] == "<REDACTED>"));
        assert_eq!(entry["request"]["cookies"][0]["name"], "session");
        assert_eq!(entry["request"]["cookies"][0]["value"], "<REDACTED>");
        assert_eq!(entry["request"]["queryString"][1]["name"], "token");
        assert_eq!(entry["request"]["queryString"][1]["value"], "<REDACTED>");
        assert!(entry["request"]["postData"]["text"]
            .as_str()
            .unwrap()
            .contains("\"password\":\"<REDACTED>\""));
        assert_eq!(entry["response"]["cookies"][0]["name"], "sid");
        assert_eq!(entry["response"]["cookies"][0]["value"], "<REDACTED>");
        assert_eq!(entry["response"]["cookies"][0]["httpOnly"], true);
        assert_eq!(entry["response"]["cookies"][0]["secure"], true);
        assert_eq!(entry["response"]["cookies"][0]["sameSite"], "Lax");
        for secret in [
            "secret-token",
            "secret-bearer",
            "secret-cookie",
            "secret-password",
            "secret-set-cookie",
            "secret-response-token",
        ] {
            assert!(!rendered.contains(secret), "leaked {secret}");
        }
    }

    #[test]
    fn api_inventory_groups_path_parameters_and_infers_schemas() {
        let mut recorder = NetworkRecorder::new();
        recorder.ingest_events(&sample_exchange());
        recorder.ingest_events(&[
            event(
                "Network.requestWillBeSent",
                json!({
                    "requestId": "req-2",
                    "timestamp": 101.0,
                    "wallTime": 1_700_000_001.0,
                    "type": "Fetch",
                    "request": {
                        "url": "https://api.example.com/v1/users/456?limit=25",
                        "method": "GET",
                        "headers": {"Authorization": "Bearer another-secret"}
                    }
                }),
            ),
            event(
                "Network.responseReceived",
                json!({
                    "requestId": "req-2",
                    "type": "Fetch",
                    "response": {
                        "status": 404,
                        "statusText": "Not Found",
                        "mimeType": "application/json",
                        "headers": {"Content-Type": "application/json"}
                    }
                }),
            ),
            event(
                "Network.loadingFinished",
                json!({"requestId": "req-2", "timestamp": 101.02, "encodedDataLength": 40}),
            ),
        ]);
        recorder.entries[0].body = Some(CapturedBody {
            text: Some(r#"{"id":123,"name":"Ada","active":true,"tags":["a","b"]}"#.to_string()),
            base64_encoded: false,
            size: Some(66),
            mime_type: Some("application/json".to_string()),
            truncated: false,
            error: None,
        });
        recorder.entries[1].body = Some(CapturedBody {
            text: Some(r#"{"error":"not found","code":404}"#.to_string()),
            base64_encoded: false,
            size: Some(32),
            mime_type: Some("application/json".to_string()),
            truncated: false,
            error: None,
        });
        let api = recorder.to_api();
        let endpoints = api["endpoints"].as_array().unwrap();
        assert_eq!(endpoints.len(), 2);
        let post = endpoints
            .iter()
            .find(|endpoint| endpoint["method"] == "POST")
            .unwrap();
        assert_eq!(post["path_template"], "/v1/users/{id}");
        assert_eq!(post["count"], 1);
        assert_eq!(post["query_parameters"][0]["name"], "limit");
        assert_eq!(post["query_parameters"][0]["schema"]["type"], "integer");
        assert_eq!(post["request_body_schema"]["type"], "object");
        assert_eq!(
            post["request_body_schema"]["properties"]["password"]["type"],
            "string"
        );
        assert_eq!(
            post["responses"]["200"]["content"]["application/json"]["schema"]["type"],
            "object"
        );
        assert_eq!(
            post["responses"]["200"]["content"]["application/json"]["schema"]["properties"]
                ["active"]["type"],
            "boolean"
        );
        assert_eq!(
            post["responses"]["200"]["content"]["application/json"]["schema"]["properties"]["tags"]
                ["type"],
            "array"
        );
        assert!(post["auth_headers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|header| header == "authorization"));
        let get = endpoints
            .iter()
            .find(|endpoint| endpoint["method"] == "GET")
            .unwrap();
        assert_eq!(get["path_template"], "/v1/users/{id}");
        assert_eq!(get["responses"]["404"]["description"], "Not Found");

        let openapi = recorder.to_openapi();
        assert_eq!(openapi["openapi"], "3.1.0");
        assert!(openapi["paths"]["/v1/users/{id}"]["post"].is_object());
        assert!(openapi["paths"]["/v1/users/{id}"]["get"].is_object());
        let post_op = &openapi["paths"]["/v1/users/{id}"]["post"];
        assert_eq!(post_op["operationId"], "postV1UsersById");
        assert!(post_op["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|parameter| parameter["name"] == "id" && parameter["in"] == "path"));
        assert!(openapi["components"]["securitySchemes"]["bearerAuth"].is_object());
        assert!(openapi["servers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|server| server["url"] == "https://api.example.com"));
        assert!(!openapi.to_string().contains("another-secret"));
        assert!(!openapi.to_string().contains("secret-password"));
    }

    #[test]
    fn redirect_chain_produces_two_har_entries() {
        let mut recorder = NetworkRecorder::new();
        recorder.ingest_events(&[
            event(
                "Network.requestWillBeSent",
                json!({
                    "requestId": "redir-1",
                    "timestamp": 10.0,
                    "wallTime": 1_700_000_000.0,
                    "request": {"url": "http://example.com/old", "method": "GET", "headers": {}}
                }),
            ),
            event(
                "Network.requestWillBeSent",
                json!({
                    "requestId": "redir-1",
                    "timestamp": 10.1,
                    "wallTime": 1_700_000_000.1,
                    "redirectResponse": {
                        "status": 302,
                        "statusText": "Found",
                        "headers": {"Location": "https://example.com/new?token=secret"}
                    },
                    "request": {"url": "https://example.com/new?token=secret", "method": "GET", "headers": {}}
                }),
            ),
            event(
                "Network.responseReceived",
                json!({
                    "requestId": "redir-1",
                    "response": {"status": 200, "statusText": "OK", "headers": {}}
                }),
            ),
            event(
                "Network.loadingFinished",
                json!({"requestId": "redir-1", "timestamp": 10.2}),
            ),
        ]);
        assert_eq!(recorder.entry_count(), 2);
        let har = recorder.to_har("Redirect", false);
        let entries = har["log"]["entries"].as_array().unwrap();
        assert_eq!(entries[0]["response"]["status"], 302);
        assert_eq!(entries[1]["response"]["status"], 200);
        assert!(entries[0]["response"]["redirectURL"]
            .as_str()
            .unwrap()
            .contains("token=<REDACTED>"));
        assert!(!har.to_string().contains("secret"));
    }

    #[test]
    fn websockets_and_event_sources_are_captured_and_redacted() {
        let mut recorder = NetworkRecorder::new();
        recorder.ingest_events(&[
            event(
                "Network.requestWillBeSent",
                json!({
                    "requestId": "sse-1",
                    "timestamp": 1.0,
                    "request": {"url": "https://example.com/events?token=secret", "method": "GET", "headers": {}}
                }),
            ),
            event(
                "Network.webSocketCreated",
                json!({"requestId": "ws-1", "url": "wss://example.com/socket?token=secret", "timestamp": 2.0}),
            ),
            event(
                "Network.webSocketWillSendHandshakeRequest",
                json!({
                    "requestId": "ws-1",
                    "timestamp": 2.1,
                    "request": {"headers": {"Cookie": "sid=secret", "Origin": "https://example.com"}}
                }),
            ),
            event(
                "Network.webSocketHandshakeResponseReceived",
                json!({
                    "requestId": "ws-1",
                    "response": {"status": 101, "headers": {"set-cookie": "ws=secret"}}
                }),
            ),
            event(
                "Network.webSocketFrameSent",
                json!({
                    "requestId": "ws-1",
                    "timestamp": 2.2,
                    "response": {"opcode": 1, "mask": true, "payloadData": "{\"token\":\"secret\",\"hello\":\"world\"}"}
                }),
            ),
            event(
                "Network.webSocketFrameReceived",
                json!({
                    "requestId": "ws-1",
                    "timestamp": 2.3,
                    "response": {"opcode": 1, "mask": false, "payloadData": "{\"password\":\"secret\",\"ok\":true}"}
                }),
            ),
            event(
                "Network.webSocketClosed",
                json!({"requestId": "ws-1", "timestamp": 2.5}),
            ),
            event(
                "Network.eventSourceMessageReceived",
                json!({
                    "requestId": "sse-1",
                    "timestamp": 3.0,
                    "eventName": "message",
                    "eventId": "1",
                    "data": "{\"token\":\"secret\",\"value\":42}"
                }),
            ),
        ]);
        let api = recorder.to_api();
        let rendered = api.to_string();
        assert!(!rendered.contains("secret"));
        let websockets = api["websockets"].as_array().unwrap();
        assert_eq!(websockets.len(), 1);
        assert!(websockets[0]["url"]
            .as_str()
            .unwrap()
            .contains("token=<REDACTED>"));
        assert_eq!(websockets[0]["handshake_response_status"], 101);
        assert_eq!(websockets[0]["frames"].as_array().unwrap().len(), 2);
        assert_eq!(websockets[0]["closed"], true);
        assert!(websockets[0]["frames"][0]["payload_data"]
            .as_str()
            .unwrap()
            .contains("<REDACTED>"));
        let sources = api["event_sources"].as_array().unwrap();
        assert_eq!(sources.len(), 1);
        assert!(sources[0]["url"]
            .as_str()
            .unwrap()
            .contains("token=<REDACTED>"));
        assert_eq!(sources[0]["messages"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn redaction_handles_queries_forms_headers_and_camel_case() {
        assert_eq!(
            redacted_url("https://example.com/a?x=1&access_token=abc#frag"),
            "https://example.com/a?x=1&access_token=<REDACTED>#frag"
        );
        assert_eq!(
            redact_query_string("a=1&password=two&flag"),
            "a=1&password=<REDACTED>&flag"
        );
        assert_eq!(
            redact_body(
                "user=ada&password=secret&remember=true",
                Some("application/x-www-form-urlencoded")
            ),
            "user=ada&password=<REDACTED>&remember=true"
        );
        assert_eq!(
            redact_body(
                r#"{"accessToken":"abc","name":"Ada","nested":{"apiKey":"xyz"}}"#,
                Some("application/json")
            ),
            r#"{"accessToken":"<REDACTED>","name":"Ada","nested":{"apiKey":"<REDACTED>"}}"#
        );
        assert!(is_sensitive_key("Authorization"));
        assert!(is_sensitive_key("X-Api-Key"));
        assert!(is_sensitive_key("accessToken"));
        assert!(is_sensitive_key("csrf-token"));
        assert!(!is_sensitive_key("monkey"));
        assert_eq!(redact_header_value("X-Trace", "abc"), "abc");
        assert_eq!(redact_header_value("X-API-Key", "abc"), "<REDACTED>");
        assert_eq!(
            parse_query_pairs("a=hello+world&b=%2F"),
            vec![
                ("a".to_string(), "hello world".to_string()),
                ("b".to_string(), "/".to_string())
            ]
        );
        assert_eq!(
            path_template("/api/v1/users/123/orders/550e8400-e29b-41d4-a716-446655440000"),
            "/api/v1/users/{id}/orders/{id_2}"
        );
        assert_eq!(path_template("/health"), "/health");
        assert_eq!(
            decode_base64("eyJvayI6dHJ1ZX0="),
            Some(br#"{"ok":true}"#.to_vec())
        );
        let html = redact_body(
            r#"<script>fetch('/api?token=secret-query',{headers:{'Authorization':'Bearer secret-token'},body:JSON.stringify({password:'secret-password'})})</script>"#,
            Some("text/html"),
        );
        assert!(!html.contains("secret-query"));
        assert!(!html.contains("secret-token"));
        assert!(!html.contains("secret-password"));
        assert!(html.contains("<REDACTED>"));
    }

    #[test]
    fn entry_cap_truncates_and_reset_clears_state() {
        let mut recorder = NetworkRecorder::new();
        recorder.set_max_entries(1);
        for (id, url) in [
            ("a", "https://example.com/1"),
            ("b", "https://example.com/2"),
        ] {
            recorder.ingest_event(&event(
                "Network.requestWillBeSent",
                json!({
                    "requestId": id,
                    "timestamp": 1.0,
                    "request": {"url": url, "method": "GET", "headers": {}}
                }),
            ));
        }
        assert_eq!(recorder.entry_count(), 1);
        assert!(recorder.truncated);
        assert!(recorder.entries()[0].request.url.ends_with("/1"));
        recorder.reset();
        assert_eq!(recorder.entry_count(), 0);
        assert!(recorder.websockets().is_empty());
        assert!(recorder.event_sources().is_empty());
        assert!(!recorder.truncated);
        assert_eq!(recorder.events_ingested, 0);
    }

    #[test]
    fn graphql_operations_are_detected() {
        let mut recorder = NetworkRecorder::new();
        recorder.ingest_events(&[
            event(
                "Network.requestWillBeSent",
                json!({
                    "requestId": "gql-1",
                    "timestamp": 1.0,
                    "type": "Fetch",
                    "request": {
                        "url": "https://api.example.com/graphql",
                        "method": "POST",
                        "headers": {"Content-Type": "application/json"},
                        "postData": "{\"operationName\":\"GetUser\",\"query\":\"query GetUser($id: ID!) { user(id: $id) { id name } }\",\"variables\":{\"id\":\"123\",\"token\":\"secret\"}}"
                    }
                }),
            ),
        ]);
        let api = recorder.to_api();
        assert_eq!(
            api["graphql"][0]["operations"][0]["operation_name"],
            "GetUser"
        );
        assert!(!api.to_string().contains("secret"));
        assert_eq!(
            api["endpoints"][0]["graphql_operations"][0]["operation_name"],
            "GetUser"
        );
    }
}
