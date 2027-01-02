use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Value, json};

// ---------------------------------------------------------------------------
// Official crate re-exports (ACP 2.1.0 support — schema 1.7)
// Types marked REPLACE in Doc/acp-migration-map.md that are wire-format
// identical to their agent_client_protocol::schema counterparts.
//
// ACP 2.1.0 (September 2026) brings:
// - Stable session restore builders (load_session*, resume_session* → RestoredSession)
// - Schema 1.7 (forward-compatible enums, improved upsert/patch-by-ID semantics for updates)
// - v2 proxy routing + native v2 MCP attachment
// - High-level v2 session builders (create/resume/fork, cloneable handles, session-wide cancel)
// - Unstable v2 features (planning, provider selection, etc.)
//
// We continue to use `agent_client_protocol::schema::v1` (the stable surface in 2.1.0)
// while extending with our own types where the crate is still conservative.
// ---------------------------------------------------------------------------
// NOTE: We do NOT yet replace types that are EXTEND or have serde differences.
// Those require careful per-type validation in later migration steps.
// ---------------------------------------------------------------------------
// Replaced in subtask 111.2-step1 + 2.1.0 refresh:
//   Group 1 — Leaf types
//   Group 2 — Slash-command types
//   Group 3 — Session list types (ListSessions* / SessionInfo)
//   Group 4 — TextContent
//
// NOT replaced (same reasons as before + 2.1.0 schema differences):
//   StopReason, ToolCall*, ContentBlock*, SessionNotification*, SessionId, etc.
// ---------------------------------------------------------------------------
pub use agent_client_protocol::schema::v1::{
    // Group 2 — Slash-command advertisement types
    AvailableCommand,
    AvailableCommandInput,
    AvailableCommandsUpdate,
    // Group 1 — Leaf types
    Implementation,
    // Group 3 — Session list / info types
    ListSessionsRequest,
    ListSessionsResponse,
    SessionInfo,
    SessionListCapabilities,
    // Group 4 — Simple text wrapper
    TextContent,
    ToolCallStatus,
    ToolKind,
    UnstructuredCommandInput,
};

// Backward-compatible aliases for Group 3 name changes.
// Old name             New crate name
// SessionListRequest → ListSessionsRequest
// SessionListResponse → ListSessionsResponse
// (SessionInfo kept its name — no alias needed.)
pub type SessionListRequest = ListSessionsRequest;
pub type SessionListResponse = ListSessionsResponse;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct SessionId(pub String);

impl SessionId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentCapabilities {
    #[serde(default, rename = "sessionCapabilities")]
    pub session_capabilities: SessionCapabilities,
    /// Advertise that this agent supports `session/load` (resume a previous
    /// conversation by ID).  Zed shows "Loading or resuming sessions is not
    /// supported by this agent." when this is absent or false.
    #[serde(default, rename = "loadSession")]
    pub load_session: bool,
    /// ACP 2.1.0: Advertise support for stable session restore builders
    /// (load_session / resume_session producing RestoredSession).
    #[serde(
        default,
        rename = "supportsSessionRestore",
        skip_serializing_if = "Option::is_none"
    )]
    pub supports_session_restore: Option<bool>,
    /// ACP 2.1.0: Advertise support for session fork.
    #[serde(
        default,
        rename = "supportsSessionFork",
        skip_serializing_if = "Option::is_none"
    )]
    pub supports_session_fork: Option<bool>,
}

impl Default for AgentCapabilities {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentCapabilities {
    pub fn new() -> Self {
        Self {
            session_capabilities: SessionCapabilities::new(),
            load_session: true,
            // ACP 2.1.0 stable session restore / fork support
            supports_session_restore: Some(true),
            supports_session_fork: Some(true),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionCapabilities {
    /// Whether this agent supports Gemini-style permission requests before tool
    /// execution. Clients that understand `session/request_permission` should
    /// check this flag before enabling the three-button permission prompt UI.
    #[serde(
        default = "default_supports_permission_requests",
        rename = "supportsPermissionRequests"
    )]
    pub supports_permission_requests: bool,
    /// Advertise `session/list` support.  The value is an empty object `{}`
    /// per the ACP spec — presence of the field (not its contents) signals
    /// that `session/list` is supported.  Use `Option<SessionListCapabilities>`
    /// so that `None` serialises as absent (field omitted) and `Some({})`
    /// serialises as `"list": {}`.
    #[serde(default, rename = "list", skip_serializing_if = "Option::is_none")]
    pub list: Option<SessionListCapabilities>,
}

// `SessionListCapabilities` is now re-exported from agent_client_protocol::schema
// (see the pub use block at the top of this file).

impl Default for SessionCapabilities {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionCapabilities {
    pub fn new() -> Self {
        Self {
            supports_permission_requests: true,
            list: Some(SessionListCapabilities::default()),
        }
    }
}

fn default_supports_permission_requests() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitializeRequest {
    #[serde(
        default = "default_protocol_version",
        deserialize_with = "deserialize_protocol_version",
        alias = "protocolVersion"
    )]
    pub protocol_version: String,
    #[serde(default, alias = "clientCapabilities")]
    pub capabilities: Value,
    #[serde(default, alias = "clientInfo")]
    pub client_info: Value,
    /// Project root sent by the client (e.g. Zed) at initialization time.
    /// Accepted under multiple field names to maximise compatibility.
    #[serde(
        default,
        alias = "workspaceRoot",
        alias = "workspace_root",
        alias = "rootUri",
        alias = "rootPath"
    )]
    pub workspace_root: Option<String>,
    /// Alternative working-directory field some clients send.
    #[serde(default, alias = "workingDirectory")]
    pub working_directory: Option<String>,
}

fn default_protocol_version() -> String {
    "1".to_string()
}

fn deserialize_protocol_version<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    let value = Value::deserialize(deserializer)?;

    match value {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i.to_string())
            } else if let Some(f) = n.as_f64() {
                Ok(f.to_string())
            } else {
                Ok("1".to_string())
            }
        }
        Value::String(s) => Ok(s),
        _ => Err(D::Error::custom(
            "protocol_version must be a number or string",
        )),
    }
}

fn serialize_protocol_version<S>(version: &str, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    // Try to parse as integer, if successful serialize as number, otherwise as string
    if let Ok(num) = version.parse::<i64>() {
        serializer.serialize_i64(num)
    } else {
        serializer.serialize_str(version)
    }
}

/// A single environment-variable credential descriptor used inside an
/// [`AuthMethod`] of type `env_var`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthEnvVar {
    /// The name of the environment variable (e.g. `"GROK_API_KEY"`).
    pub name: String,
    /// Optional human-readable label for the variable shown in editor UI.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Whether the value should be treated as a secret (default: `true`).
    #[serde(default = "auth_env_var_default_secret")]
    pub secret: bool,
}

fn auth_env_var_default_secret() -> bool {
    true
}

impl AuthEnvVar {
    /// Create a simple secret env-var descriptor.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            label: None,
            secret: true,
        }
    }

    /// Attach a human-readable label shown in the editor UI.
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }
}

/// Declares one authentication method supported by this agent.
///
/// The ACP Registry requires at least one of `"terminal"` or `"agent"` type.
///
/// Serialised examples:
/// ```json
/// { "id": "xai-api-key", "type": "env_var", "vars": [{ "name": "GROK_API_KEY" }] }
/// { "id": "grok-setup",  "type": "terminal", "args": ["setup"] }
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthMethod {
    /// Stable identifier used by the client to reference this method.
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// Optional description shown in editor UI.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Auth method type: `"env_var"`, `"terminal"`, or `"agent"`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Required for `env_var` type — the environment variables to collect.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub vars: Vec<AuthEnvVar>,
    /// Required for `terminal` type — the CLI arguments that invoke the setup
    /// flow (e.g. `["setup"]`).  These **replace** the agent's default args
    /// when the client launches the terminal setup binary.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub args: Vec<String>,
    /// Optional URL linking to a page where the user can obtain credentials.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

impl AuthMethod {
    /// Create an `env_var` auth method.
    pub fn env_var(id: impl Into<String>, name: impl Into<String>, vars: Vec<AuthEnvVar>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: None,
            kind: "env_var".to_string(),
            vars,
            args: Vec::new(),
            link: None,
        }
    }

    /// Create a `terminal` auth method.
    ///
    /// `args` are the CLI arguments the client passes to the agent binary to
    /// invoke the interactive setup flow (e.g. `vec!["setup"]`).
    ///
    /// Per the ACP Registry requirements this is one of the two accepted auth
    /// methods (`"terminal"` or `"agent"`) that qualifies an agent for listing.
    pub fn terminal(
        id: impl Into<String>,
        name: impl Into<String>,
        args: Vec<impl Into<String>>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: None,
            kind: "terminal".to_string(),
            vars: Vec::new(),
            args: args.into_iter().map(Into::into).collect(),
            link: None,
        }
    }

    /// Create an `agent` auth method (agent manages its own OAuth flow).
    pub fn agent(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: None,
            kind: "agent".to_string(),
            vars: Vec::new(),
            args: Vec::new(),
            link: None,
        }
    }

    /// Attach an optional description.
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// Attach an optional link to a credential page.
    pub fn with_link(mut self, link: impl Into<String>) -> Self {
        self.link = Some(link.into());
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitializeResponse {
    #[serde(
        rename = "protocolVersion",
        serialize_with = "serialize_protocol_version"
    )]
    pub protocol_version: String,
    #[serde(rename = "agentCapabilities")]
    pub agent_capabilities: AgentCapabilities,
    #[serde(rename = "agentInfo")]
    pub agent_info: Implementation,
    /// Authentication methods this agent supports.  Declared during
    /// `initialize` so that ACP clients can show appropriate credential UI
    /// before the first `session/prompt`.
    #[serde(rename = "authMethods", skip_serializing_if = "Vec::is_empty", default)]
    pub auth_methods: Vec<AuthMethod>,
}

impl InitializeResponse {
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            protocol_version: version.into(),
            agent_capabilities: AgentCapabilities::new(),
            agent_info: Implementation::new("grok-cli", env!("CARGO_PKG_VERSION")),
            auth_methods: Vec::new(),
        }
    }

    /// ACP 2.1.0: Declare that we speak schema 1.7 / v2 surface.
    pub fn with_protocol_2_1(mut self) -> Self {
        self.protocol_version = "2".to_string();
        self
    }

    pub fn agent_capabilities(mut self, caps: AgentCapabilities) -> Self {
        self.agent_capabilities = caps;
        self
    }

    pub fn agent_info(mut self, info: Implementation) -> Self {
        self.agent_info = info;
        self
    }

    /// Declare the authentication methods this agent supports.
    pub fn auth_methods(mut self, methods: Vec<AuthMethod>) -> Self {
        self.auth_methods = methods;
        self
    }
}

// `Implementation` is now re-exported from agent_client_protocol::schema
// (see the pub use block at the top of this file).
// The crate's Implementation::new(name, version) has the same signature.
// Extra optional fields (title, meta) are None by default and omitted from JSON.

#[derive(Debug, Serialize, Deserialize)]
pub struct NewSessionRequest {
    #[serde(default, alias = "sessionCapabilities")]
    pub capabilities: Value,
    /// Accepts `workspaceRoot` (Zed).
    #[serde(default, alias = "workspaceRoot")]
    pub workspace_root: Option<String>,
    /// Accepts `workingDirectory` (Zed) or `cwd` (Gemini CLI).
    #[serde(default, alias = "workingDirectory", alias = "cwd")]
    pub working_directory: Option<String>,
    /// MCP server configurations forwarded by the client (Gemini CLI sends this).
    /// Stored for future MCP bridging; ignored for now.
    #[serde(default, rename = "mcpServers")]
    pub mcp_servers: Vec<Value>,
}

// ---------------------------------------------------------------------------
// ACP mode / model metadata returned in session/new response
// (required by Gemini CLI to complete its initialisation handshake)
// ---------------------------------------------------------------------------

/// A single interaction mode advertised to the client.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpModeInfo {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl AcpModeInfo {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: None,
        }
    }
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }
}

/// The full modes block returned inside session/new responses.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpModesInfo {
    #[serde(rename = "availableModes")]
    pub available_modes: Vec<AcpModeInfo>,
    #[serde(rename = "currentModeId")]
    pub current_mode_id: String,
}

impl AcpModesInfo {
    pub fn new(available_modes: Vec<AcpModeInfo>, current_mode_id: impl Into<String>) -> Self {
        Self {
            available_modes,
            current_mode_id: current_mode_id.into(),
        }
    }
}

/// A single model entry advertised to the client.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpModelInfo {
    #[serde(rename = "modelId")]
    pub model_id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl AcpModelInfo {
    pub fn new(model_id: impl Into<String>, name: impl Into<String>) -> Self {
        let id = model_id.into();
        let nm = name.into();
        Self {
            model_id: id,
            name: nm,
            description: None,
        }
    }
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }
}

/// The full models block returned inside session/new responses.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpModelsInfo {
    #[serde(rename = "availableModels")]
    pub available_models: Vec<AcpModelInfo>,
    #[serde(rename = "currentModelId")]
    pub current_model_id: String,
}

impl AcpModelsInfo {
    pub fn new(available_models: Vec<AcpModelInfo>, current_model_id: impl Into<String>) -> Self {
        Self {
            available_models,
            current_model_id: current_model_id.into(),
        }
    }
}

// ---------------------------------------------------------------------------
// session/new response
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewSessionResponse {
    #[serde(rename = "sessionId")]
    pub session_id: SessionId,
    /// Available interaction modes (e.g. default / autoEdit / yolo / plan).
    /// Optional so existing Zed integration is unaffected if omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modes: Option<AcpModesInfo>,
    /// Available AI models and the currently active model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<AcpModelsInfo>,
}

impl NewSessionResponse {
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            modes: None,
            models: None,
        }
    }

    /// Attach modes information to the response.
    pub fn with_modes(mut self, modes: AcpModesInfo) -> Self {
        self.modes = Some(modes);
        self
    }

    /// Attach models information to the response.
    pub fn with_models(mut self, models: AcpModelsInfo) -> Self {
        self.models = Some(models);
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptRequest {
    #[serde(alias = "sessionId")]
    pub session_id: SessionId,
    pub prompt: Vec<ContentBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ContentBlock {
    #[serde(rename = "text")]
    Text(TextContent),
    #[serde(rename = "resource")]
    Resource(ResourceContent),
    #[serde(rename = "resource_link")]
    ResourceLink(ResourceLinkContent),
}

// `TextContent` is now re-exported from agent_client_protocol::schema
// (see the pub use block at the top of this file).
// The crate version adds optional `annotations` and `meta` fields, both
// `None` by default and omitted via `#[skip_serializing_none]`.  Wire format
// is identical to our previous single-field struct.  `::new(text)` is present.

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceContent {
    pub resource: EmbeddedResourceResource,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EmbeddedResourceResource {
    TextResourceContents(TextResourceContents),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextResourceContents {
    pub uri: String,
    pub text: String,
    #[serde(rename = "mimeType", skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceLinkContent {
    pub uri: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptResponse {
    #[serde(rename = "stopReason")]
    pub stop_reason: StopReason,
}

impl PromptResponse {
    pub fn new(stop_reason: StopReason) -> Self {
        Self { stop_reason }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    StopSequence,
    ToolUse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionNotification {
    #[serde(rename = "sessionId")]
    pub session_id: SessionId,
    pub update: SessionUpdate,
}

impl SessionNotification {
    pub fn new(session_id: SessionId, update: SessionUpdate) -> Self {
        Self { session_id, update }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "sessionUpdate")]
pub enum SessionUpdate {
    #[serde(rename = "agent_message_chunk")]
    AgentMessageChunk(ContentChunk),
    /// Sent after session creation (and any time the set changes) to advertise
    /// the slash commands this agent supports.
    #[serde(rename = "available_commands_update")]
    AvailableCommandsUpdate(AvailableCommandsUpdate),
    /// Notification that a new tool call has been initiated.
    #[serde(rename = "tool_call")]
    ToolCall(ToolCall),
    /// Update on the status or results of a tool call.
    #[serde(rename = "tool_call_update")]
    ToolCallUpdate(ToolCallUpdate),

    // ── New ACP feedback extensions (Tasks 128-130) ─────────────────────────
    /// Real-time sub-agent lifecycle events (spawn, fork, join, cancel).
    #[serde(rename = "agent_activity")]
    AgentActivity(AgentActivityUpdate),

    /// Streaming partial thinking / reasoning trace.
    #[serde(rename = "thinking_update")]
    ThinkingUpdate(ThinkingUpdate),

    /// Context / token usage report after each turn.
    #[serde(rename = "context_usage_update")]
    ContextUsageUpdate(ContextUsageUpdate),

    /// Dynamic status bar + action bar (Task 164 — ACP v0.15 UI parity).
    #[serde(rename = "status_bar_update")]
    StatusBarUpdate(StatusBarUpdate),

    /// Structured thinking block (native collapsible trace).
    #[serde(rename = "thinking_block_update")]
    ThinkingBlockUpdate(ThinkingBlockUpdate),

    /// Raw/custom status or action-bar payloads (fallback).
    #[serde(rename = "raw")]
    Raw(serde_json::Value),
}

// `ToolKind` and `ToolCallStatus` are now re-exported from agent_client_protocol::schema
// (see the pub use block at the top of this file).
// ToolKind: crate is a superset (adds Delete, Move, Fetch, SwitchMode) — safe because
//   we only construct Execute and never match exhaustively.
// ToolCallStatus: identical 4-variant set (Pending, InProgress, Completed, Failed).

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub tool_call_id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<ToolKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<ToolCallStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locations: Option<Vec<ToolCallLocation>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Vec<ToolCallContent>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallUpdate {
    pub tool_call_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<ToolKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<ToolCallStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locations: Option<Vec<ToolCallLocation>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Vec<ToolCallContent>>,
}

/// Matches the wire format of `agent-client-protocol-schema` 1.1.0:
/// `{"type": "content", "content": {"type": "text", "text": "..."}}`
///
/// The crate's `ToolCallContent::Content(Content { content: ContentBlock })`
/// wraps a `ContentBlock` under the key `"content"`.  We mirror that
/// structure so the JSON round-trip in `local_notif_to_crate` succeeds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolCallContent {
    Content(ToolCallContentInner),
}

/// Inner wrapper for `ToolCallContent::Content`; holds a single `ContentBlock`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallContentInner {
    pub content: ContentBlock,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallLocation {
    pub uri: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<ToolCallRange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallRange {
    pub start: Position,
    pub end: Position,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentChunk {
    pub content: ContentBlock,
}

impl ContentChunk {
    pub fn new(content: ContentBlock) -> Self {
        Self { content }
    }
}

// ── ACP Feedback Extensions (Tasks 128-130) ──────────────────────────────────

/// Sub-agent activity notification (Task 128).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentActivityUpdate {
    pub agent_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub status: AgentActivityStatus,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentActivityStatus {
    Spawned,
    Forked,
    Joined,
    Cancelled,
    Failed,
}

/// Partial thinking trace (Task 129).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThinkingUpdate {
    pub content: String,
    #[serde(default)]
    pub is_final: bool,
}

/// Context / token usage report (Task 130).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsageUpdate {
    pub current_tokens: usize,
    pub max_tokens: usize,
    pub message_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent_used: Option<f32>,
}

impl ContextUsageUpdate {
    pub fn new(current: usize, max: usize, messages: usize) -> Self {
        let pct = if max > 0 {
            Some((current as f32 / max as f32) * 100.0)
        } else {
            None
        };
        Self {
            current_tokens: current,
            max_tokens: max,
            message_count: messages,
            percent_used: pct,
        }
    }
}

/// Dynamic status bar state (Task 164).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusBarUpdate {
    pub model: String,
    pub thinking_mode: String,
    pub current_tokens: usize,
    pub max_tokens: usize,
    pub context_percent: f32,
    pub is_generating: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_items: Option<Vec<String>>,
}

impl StatusBarUpdate {
    pub fn new(
        model: impl Into<String>,
        thinking_mode: impl Into<String>,
        current: usize,
        max: usize,
        percent: f32,
        generating: bool,
    ) -> Self {
        Self {
            model: model.into(),
            thinking_mode: thinking_mode.into(),
            current_tokens: current,
            max_tokens: max,
            context_percent: percent,
            is_generating: generating,
            action_items: None,
        }
    }
}

/// Structured thinking block for native collapsible rendering (Task 164).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThinkingBlockUpdate {
    pub content: String,
    pub is_final: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_count: Option<usize>,
}

impl ThinkingBlockUpdate {
    pub fn new(content: impl Into<String>, is_final: bool) -> Self {
        Self {
            content: content.into(),
            is_final,
            token_count: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Slash-command advertisement types (ACP `available_commands_update`)
// ---------------------------------------------------------------------------
// All three types are now re-exported from agent_client_protocol::schema
// (see the pub use block at the top of this file).
//
// Wire format verification:
//   - AvailableCommandsUpdate: field "availableCommands" serialised by
//     camelCase rename_all — identical to our previous explicit rename.
//   - AvailableCommand: name/description/input fields; extra meta field
//     is None by default and omitted via skip_serializing_none.
//   - AvailableCommandInput: #[serde(untagged)] enum with single Unstructured
//     variant — serialises to {"hint":"..."} same as our previous struct.
//
// Callsite change in slash_commands.rs:
//   .with_input(hint)  →  .input(AvailableCommandInput::Unstructured(
//                              UnstructuredCommandInput::new(hint)))

// ---------------------------------------------------------------------------
// ACP Gemini-style permission types (session/request_permission RPC)
// ---------------------------------------------------------------------------

/// Semantic intent of a permission option presented to the user.
///
/// Maps to the three standard Gemini permission button kinds:
///
/// | Variant      | `option_id`       | UI label       |
/// |--------------|-------------------|----------------|
/// | `AllowAlways`| `"proceed_always"`| "Always Allow" |
/// | `AllowOnce`  | `"proceed_once"`  | "Allow"        |
/// | `RejectOnce` | `"cancel"`        | "Reject"       |
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionKind {
    /// Grant permission for this tool for the remainder of the session.
    AllowAlways,
    /// Grant permission for this single tool invocation only.
    AllowOnce,
    /// Deny permission for this tool invocation.
    RejectOnce,
}

/// A single button in the Gemini-style three-button permission prompt.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    /// Stable identifier sent back by the client in [`PermissionOutcome`].
    /// Standard values: `"proceed_always"`, `"proceed_once"`, `"cancel"`.
    pub option_id: String,
    /// Human-readable label shown in the client UI button (e.g. `"Always Allow"`).
    pub name: String,
    /// Semantic kind so the client can colour or style the button appropriately.
    pub kind: PermissionKind,
}

impl PermissionOption {
    /// Construct a single permission option directly.
    pub fn new(
        option_id: impl Into<String>,
        name: impl Into<String>,
        kind: PermissionKind,
    ) -> Self {
        Self {
            option_id: option_id.into(),
            name: name.into(),
            kind,
        }
    }
}

/// Returns the canonical three permission options used by the Gemini-style UI.
///
/// These match the three buttons shown to the user:
///
/// ```text
/// [ Always Allow ]  [ Allow ]  [ Reject ]
/// ```
///
/// The client echoes back the chosen `option_id` inside [`PermissionOutcome`].
pub fn default_permission_options() -> Vec<PermissionOption> {
    vec![
        PermissionOption::new(
            "proceed_always",
            "Always Allow",
            PermissionKind::AllowAlways,
        ),
        PermissionOption::new("proceed_once", "Allow", PermissionKind::AllowOnce),
        PermissionOption::new("cancel", "Reject", PermissionKind::RejectOnce),
    ]
}

/// The nested `toolCall` object inside `session/request_permission` params.
/// Mirrors the `ToolCallUpdate` shape from the ACP spec.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionToolCall {
    /// Identifier of the tool call awaiting permission.
    pub tool_call_id: String,
    /// Optional human-readable title for the permission dialog.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional tool category hint for UI icons.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<ToolKind>,
    /// Optional current status (typically `pending` before permission is granted).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<ToolCallStatus>,
}

/// Parameters sent from the agent to the client in a `session/request_permission`
/// JSON-RPC request.  Conforms to the official ACP spec:
/// https://agentclientprotocol.com/protocol/tool-calls#requesting-permission
///
/// The client must reply with a JSON-RPC *response* whose `result` field
/// deserialises as [`PermissionOutcome`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPermissionParams {
    /// The ACP session this permission request belongs to.
    pub session_id: SessionId,
    /// The tool call that requires permission before it can run.
    pub tool_call: PermissionToolCall,
    /// The ordered list of permission options for the user to choose from.
    /// Callers should use [`default_permission_options()`] for the standard layout.
    pub options: Vec<PermissionOption>,
}

impl RequestPermissionParams {
    /// Convenience constructor.
    pub fn new(
        session_id: SessionId,
        tool_call_id: impl Into<String>,
        title: Option<impl Into<String>>,
        kind: Option<ToolKind>,
    ) -> Self {
        Self {
            session_id,
            tool_call: PermissionToolCall {
                tool_call_id: tool_call_id.into(),
                title: title.map(|t| t.into()),
                kind,
                status: Some(ToolCallStatus::Pending),
            },
            options: default_permission_options(),
        }
    }
}

/// Inner detail of a `session/request_permission` outcome.
///
/// Serialises as:
/// - `{"outcome": "cancelled"}` — user dismissed or prompt turn was cancelled
/// - `{"outcome": "selected", "optionId": "..."}` — user clicked a button
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum OutcomeDetail {
    /// The prompt turn was cancelled before the user responded.
    #[serde(rename = "cancelled")]
    Cancelled,
    /// The user selected one of the offered permission options.
    #[serde(rename = "selected")]
    Selected {
        #[serde(rename = "optionId")]
        option_id: String,
    },
}

/// The client's response to a `session/request_permission` JSON-RPC request.
/// Deserialised from the `result` field of the matching response.
///
/// Per ACP spec the result shape is:
/// `{"outcome": {"outcome": "selected", "optionId": "..."}}` or
/// `{"outcome": {"outcome": "cancelled"}}`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOutcome {
    pub outcome: OutcomeDetail,
}

impl PermissionOutcome {
    /// Build a cancelled outcome — used when the prompt turn is cancelled or
    /// when the client disconnects (e.g. Starlink handover) before responding.
    pub fn cancel() -> Self {
        Self {
            outcome: OutcomeDetail::Cancelled,
        }
    }

    /// Build a proceed-once outcome — used when the client does not support
    /// `session/request_permission` (returns a JSON-RPC error) so that tools
    /// still execute rather than being silently blocked.
    pub fn proceed_once() -> Self {
        Self {
            outcome: OutcomeDetail::Selected {
                option_id: "proceed_once".to_string(),
            },
        }
    }

    /// Returns `true` when this outcome represents a denial of the tool call.
    pub fn is_cancelled(&self) -> bool {
        matches!(self.outcome, OutcomeDetail::Cancelled)
    }

    /// Returns `true` when this outcome means the tool should be allowed for
    /// all future same-tool invocations in the session.
    pub fn is_always_allow(&self) -> bool {
        matches!(&self.outcome, OutcomeDetail::Selected { option_id } if option_id == "proceed_always")
    }

    /// Returns the selected `option_id`, or `None` if the outcome was cancelled.
    pub fn option_id(&self) -> Option<&str> {
        match &self.outcome {
            OutcomeDetail::Selected { option_id } => Some(option_id.as_str()),
            OutcomeDetail::Cancelled => None,
        }
    }
}

pub struct ProtocolVersion;

impl ProtocolVersion {
    /// ACP 2.1.0 stable surface (schema 1.7)
    pub const LATEST: &'static str = "2";
    pub const V2: &'static str = "2";
    pub const V2_1: &'static str = "2.1";
    pub const V1: &'static str = "1";
    pub const SCHEMA_1_7: &'static str = "1.7";
    pub const DATE_FORMAT: &'static str = "2024-04-15";
}

pub struct MethodNames {
    pub initialize: &'static str,
    pub session_new: &'static str,
    pub session_prompt: &'static str,
    /// Gemini-style pre-tool-execution permission prompt sent by the agent.
    pub session_request_permission: &'static str,
    /// List sessions known to this agent.
    pub session_list: &'static str,
    /// Load (resume) a previously created session.
    pub session_load: &'static str,
    /// Logout / end authenticated session (stable May 2026).
    pub logout: &'static str,
    /// Cancel an in-flight request (stable).
    pub cancel: &'static str,
    /// Update session metadata (title, status, etc.).
    pub session_info_update: &'static str,
    /// Model configuration options category (stable).
    pub model_config_options: &'static str,
}

pub const AGENT_METHOD_NAMES: MethodNames = MethodNames {
    initialize: "initialize",
    session_new: "session/new",
    session_prompt: "session/prompt",
    session_request_permission: "session/request_permission",
    session_list: "session/list",
    session_load: "session/load",
    logout: "logout",
    cancel: "cancel",
    session_info_update: "session/info_update",
    model_config_options: "model/config_options",
};

// ---------------------------------------------------------------------------
// Stable ACP v2 method request/response types (Task 262)
// These are defined locally because the agent_client_protocol crate schema
// may not yet expose typed structs for the newly stabilized methods.
// They are used for documentation, tests, and potential future typed routing.
// Wire format matches the handlers in src/acp/handlers.rs.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LogoutRequest {
    #[serde(rename = "sessionId", skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogoutResponse {
    #[serde(default)]
    pub ok: bool,
}

impl Default for LogoutResponse {
    fn default() -> Self {
        Self { ok: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CancelRequest {
    #[serde(rename = "sessionId", skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(rename = "requestId", skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelResponse {
    pub cancelled: bool,
    #[serde(rename = "requestId", skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionInfoUpdateRequest {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfoUpdateResponse {
    #[serde(default)]
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ModelConfigOptionsRequest {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelConfigOptionsResponse {
    pub category: String,
    pub title: String,
    pub description: String,
    pub options: Value,
}

// ---------------------------------------------------------------------------
// session/list types
// ---------------------------------------------------------------------------
// `SessionListRequest`, `SessionInfo`, and `SessionListResponse` are now
// re-exported from agent_client_protocol::schema under their canonical crate
// names (`ListSessionsRequest`, `SessionInfo`, `ListSessionsResponse`).
// The old names remain available via the type aliases declared at the top of
// this file.  Key field-type changes from our previous local definitions:
//   • ListSessionsRequest::cwd  is now Option<PathBuf> (was Option<String>)
//   • SessionInfo::session_id   is now schema::SessionId  (Arc<str>-backed)
//   • SessionInfo::cwd          is now PathBuf            (was String)
// All changes are wire-format compatible (PathBuf ↔ String in JSON).
// Callsite update: handle_session_list in cli/commands/acp.rs now uses
//   req.cwd.as_deref().and_then(|p| p.to_str()).unwrap_or("")
// instead of req.cwd.as_deref().unwrap_or("").

// ---------------------------------------------------------------------------
// session/load + session/fork types  (ACP 2.1.0 stable session restore & fork)
// ---------------------------------------------------------------------------

/// Request body for `session/load`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionLoadRequest {
    /// The session ID to resume.
    #[serde(rename = "sessionId")]
    pub session_id: SessionId,
    /// Working directory for the resumed session.
    #[serde(default, alias = "cwd", alias = "workspaceRoot")]
    pub cwd: Option<String>,
    /// MCP servers the client wants connected (may be empty).
    #[serde(default, rename = "mcpServers")]
    pub mcp_servers: Vec<Value>,
}

/// ACP 2.1.0: Stable RestoredSession container.
///
/// Produced by load_session / resume_session builders.
/// Contains the active session handle plus the exact operation response
/// so that routing is active before restore requests are published and
/// failed restores cleanly drop provisional routing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoredSession {
    /// The restored/active session.
    pub session: ActiveSession,
    /// The raw operation response (for clients that need the exact shape).
    pub response: Value,
}

/// Lightweight active session descriptor returned after restore/resume.
/// (Matches the spirit of ACP 2.1.0 ActiveSession.)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveSession {
    #[serde(rename = "sessionId")]
    pub session_id: SessionId,
    pub cwd: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
}

impl RestoredSession {
    pub fn new(session_id: SessionId, cwd: Option<String>, response: Value) -> Self {
        Self {
            session: ActiveSession {
                session_id,
                cwd,
                status: Some("restored".to_string()),
            },
            response,
        }
    }
}

/// ACP 2.1.0 helper: build a standard LoadSessionResponse that also
/// satisfies the new stable restore contract.
pub fn make_load_session_response(session_id: &SessionId) -> Value {
    json!({
        "sessionId": session_id.0,
        "restored": true
    })
}

// ---------------------------------------------------------------------------
// session/fork (ACP 2.1.0 high-level v2 session builder)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionForkRequest {
    #[serde(rename = "sessionId")]
    pub session_id: SessionId,
    /// Optional new session ID the client would like. If omitted we generate one.
    #[serde(rename = "newSessionId", skip_serializing_if = "Option::is_none")]
    pub new_session_id: Option<SessionId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionForkResponse {
    #[serde(rename = "newSessionId")]
    pub new_session_id: SessionId,
    /// Whether the fork succeeded and the new session is ready.
    #[serde(default)]
    pub success: bool,
}

impl SessionForkResponse {
    pub fn new(new_session_id: SessionId) -> Self {
        Self {
            new_session_id,
            success: true,
        }
    }
}

/// Client-provided capabilities received during the `initialize` handshake.
/// This is the mechanism by which Zed (and other ACP clients) can advertise
/// their own MCP servers / tools so the agent can discover and use them.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClientCapabilities {
    /// List of MCP servers the client (Zed) has configured and is willing to
    /// expose to the agent.  Each entry is kept as a raw `Value` because the
    /// exact schema varies between clients.
    #[serde(default, rename = "mcpServers")]
    pub mcp_servers: Vec<Value>,

    /// Optional list of tools the client advertises (some clients send this
    /// instead of / in addition to mcpServers).
    #[serde(default)]
    pub tools: Vec<Value>,

    /// Any other capability flags the client may send.
    #[serde(flatten)]
    pub extra: std::collections::HashMap<String, Value>,
}

impl ClientCapabilities {
    /// Returns `true` if the client advertised any MCP servers or tools.
    pub fn has_tools(&self) -> bool {
        !self.mcp_servers.is_empty() || !self.tools.is_empty()
    }

    /// Total number of advertised tools / MCP servers.
    pub fn tool_count(&self) -> usize {
        self.mcp_servers.len() + self.tools.len()
    }
}

impl InitializeRequest {
    /// Parse the raw `capabilities` field into a typed `ClientCapabilities`.
    /// Returns a default (empty) struct on parse failure so the handshake never
    /// breaks because of a malformed client payload.
    pub fn client_capabilities(&self) -> ClientCapabilities {
        serde_json::from_value(self.capabilities.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod serialization_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_request_permission_params_serialization() {
        let params = RequestPermissionParams::new(
            SessionId::new("sess-abc"),
            "tc-1",
            Some("Run shell command"),
            Some(ToolKind::Execute),
        );

        let json_val = serde_json::to_value(&params).unwrap();

        // Top-level ACP spec fields
        assert!(json_val.get("sessionId").is_some(), "sessionId missing");
        assert!(json_val.get("toolCall").is_some(), "toolCall missing");
        assert!(json_val.get("options").is_some(), "options missing");

        // requestId, title, message must NOT be top-level (spec does not have them)
        assert!(
            json_val.get("requestId").is_none(),
            "requestId must be absent per spec"
        );
        assert!(
            json_val.get("title").is_none(),
            "title must be absent per spec"
        );
        assert!(
            json_val.get("message").is_none(),
            "message must be absent per spec"
        );

        // toolCall nesting
        let tool_call = &json_val["toolCall"];
        assert_eq!(tool_call["toolCallId"], "tc-1");
        assert_eq!(tool_call["status"], "pending");

        // Three standard options
        let options = json_val["options"].as_array().unwrap();
        assert_eq!(options.len(), 3);
        assert_eq!(options[0]["optionId"], "proceed_always");
        assert_eq!(options[1]["optionId"], "proceed_once");
        assert_eq!(options[2]["optionId"], "cancel");

        // kind serialises as snake_case per spec
        assert_eq!(options[0]["kind"], "allow_always");
        assert_eq!(options[1]["kind"], "allow_once");
        assert_eq!(options[2]["kind"], "reject_once");

        // Round-trip
        let re: RequestPermissionParams = serde_json::from_value(json_val).unwrap();
        assert_eq!(re.tool_call.tool_call_id, "tc-1");
        assert_eq!(re.options[0].option_id, "proceed_always");
    }

    #[test]
    fn test_permission_outcome_helpers() {
        // Cancel outcome
        let cancel = PermissionOutcome::cancel();
        assert!(cancel.is_cancelled());
        assert!(!cancel.is_always_allow());
        assert_eq!(cancel.option_id(), None);

        // Proceed-once outcome
        let once = PermissionOutcome::proceed_once();
        assert!(!once.is_cancelled());
        assert!(!once.is_always_allow());
        assert_eq!(once.option_id(), Some("proceed_once"));

        // Always-allow outcome
        let always = PermissionOutcome {
            outcome: OutcomeDetail::Selected {
                option_id: "proceed_always".to_string(),
            },
        };
        assert!(always.is_always_allow());
        assert!(!always.is_cancelled());

        // ACP spec response shape: {"outcome":{"outcome":"selected","optionId":"proceed_always"}}
        let json_val = serde_json::to_value(&always).unwrap();
        let inner = &json_val["outcome"];
        assert_eq!(inner["outcome"], "selected");
        assert_eq!(inner["optionId"], "proceed_always");

        // Cancelled shape: {"outcome":{"outcome":"cancelled"}}
        let cancel_json = serde_json::to_value(&cancel).unwrap();
        assert_eq!(cancel_json["outcome"]["outcome"], "cancelled");
        assert!(cancel_json["outcome"].get("optionId").is_none());
    }

    #[test]
    fn test_session_capabilities_serializes_permission_flag() {
        let caps = SessionCapabilities::new();
        let json_val = serde_json::to_value(&caps).unwrap();
        assert_eq!(
            json_val["supportsPermissionRequests"], true,
            "supportsPermissionRequests must default to true"
        );
    }

    #[test]
    fn test_session_notification_serialization() {
        let text = "Hello world";
        let content = ContentBlock::Text(TextContent::new(text));
        let update = SessionUpdate::AgentMessageChunk(ContentChunk::new(content));
        let notification = SessionNotification::new(SessionId::new("session-123"), update);

        let json = serde_json::to_string_pretty(&notification).unwrap();
        println!("Serialized Notification: {}", json);

        let expected = json!({
            "sessionId": "session-123",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {
                    "type": "text",
                    "text": "Hello world"
                }
            }
        });

        assert_eq!(serde_json::to_value(&notification).unwrap(), expected);
    }

    #[test]
    fn test_client_capabilities_parsing() {
        // Test empty capabilities
        let req = InitializeRequest {
            protocol_version: "1".to_string(),
            capabilities: json!({}),
            client_info: json!({}),
            workspace_root: None,
            working_directory: None,
        };
        let caps = req.client_capabilities();
        assert!(!caps.has_tools());
        assert_eq!(caps.tool_count(), 0);

        // Test with mcpServers
        let req_with_mcp = InitializeRequest {
            protocol_version: "1".to_string(),
            capabilities: json!({
                "mcpServers": [
                    {"name": "filesystem", "command": "mcp-filesystem"}
                ]
            }),
            client_info: json!({}),
            workspace_root: None,
            working_directory: None,
        };
        let caps = req_with_mcp.client_capabilities();
        assert!(caps.has_tools());
        assert_eq!(caps.tool_count(), 1);
        assert_eq!(caps.mcp_servers.len(), 1);
    }
}
