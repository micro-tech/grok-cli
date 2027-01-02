//! Chat turn orchestration for ACP (Task 280).
//!
//! This module extracts the complex tool-using chat loop out of the
//! monolithic `handle_chat_completion` in `mod.rs`.
//!
//! Goals:
//! - Clear ownership of the message history during a turn (Task 269 style)
//! - Separated concerns: API call, tool execution, permission, emission
//! - Easier to test individual phases

use crate::acp::context_trim::{estimate_tokens, model_context_budget, trim_to_token_budget};
use crate::acp::protocol::{
    SessionUpdate, ToolCall as ProtocolToolCall, ToolCallStatus, ToolCallUpdate,
};
use crate::acp::status_bar::StatusBarState;
use crate::acp::{GrokAcpAgent, PermissionBridge};
use crate::content_to_string;
use crate::context::prompt_builder::build_prompt_with_delta;
use crate::context::tool_optimizer::compress_schema;
use crate::tools;
use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::oneshot;
use tracing::{info, warn};

/// Outcome of a single chat turn (one model response + optional tool processing).
#[derive(Debug)]
pub struct TurnOutcome {
    pub response_text: String,
    pub had_tool_calls: bool,
    pub loop_count: u32,
    pub finished: bool,
}

/// Internal state for one chat turn. Owns the working message history.
pub struct ChatTurn {
    pub messages: Vec<Value>,
    pub model: String,
    pub temperature: f32,
    pub max_tokens: u32,
    pub thinking_mode: crate::config::ThinkingMode,
    pub loop_count: u32,
    pub max_loops: u32,
    pub newly_always_allowed: Vec<String>,
    pub local_bayes: crate::bayes::BayesianEngine,
    /// Tool definitions sent with each API call this turn.
    ///
    /// Starts as the core toolset ([`crate::tools::registry::get_core_tool_definitions`])
    /// to keep per-request token cost low; the model can unlock more via
    /// `tool_search`, which appends matching definitions here for the rest
    /// of the session.
    pub tool_defs: Vec<Value>,
}

impl ChatTurn {
    pub fn new(
        messages: Vec<Value>,
        model: String,
        temperature: f32,
        max_tokens: u32,
        thinking_mode: crate::config::ThinkingMode,
        local_bayes: crate::bayes::BayesianEngine,
        max_loops: u32,
    ) -> Self {
        Self {
            messages,
            model,
            temperature,
            max_tokens,
            thinking_mode,
            loop_count: 0,
            max_loops,
            newly_always_allowed: Vec::new(),
            local_bayes,
            // Start with the core toolset only; `tool_search` unlocks more on
            // demand (see `unlock_tools_from_search`). The caller may override
            // this with the full set when `acp.core_toolset_only` is false.
            tool_defs: crate::tools::registry::get_core_tool_definitions().to_vec(),
        }
    }

    /// Re-apply trimming guards before an API call.
    pub fn reapply_trims(&mut self, config: &crate::config::Config) {
        // Task 465: tool results are truncated at the single append point
        // (utils::messages::tool_result_capped), so no per-loop sweep here.
        let max_hist = config.acp.max_history_messages;
        if self.messages.len() > max_hist {
            let drop = self.messages.len() - max_hist;
            self.messages.drain(0..drop);
        }

        let limit = model_context_budget(
            &self.model,
            config.acp.max_context_tokens,
            config.acp.grok4_max_context_tokens,
        );
        let est = estimate_tokens(&self.messages);
        if est > limit {
            let before = self.messages.len();
            trim_to_token_budget(&mut self.messages, limit);
            warn!(
                "⚠️  Mid-loop context trim (iter {}): ~{} est. tokens > {} limit. Dropped {}.",
                self.loop_count,
                est,
                limit,
                before - self.messages.len()
            );
        }
    }

    /// Returns true if we should stop the tool loop.
    pub fn should_stop_loop(&self) -> bool {
        self.loop_count >= self.max_loops
    }

    /// Increment loop counter and return current count.
    pub fn next_loop(&mut self) -> u32 {
        self.loop_count += 1;
        self.loop_count
    }

    /// Execute the full tool-using chat turn loop.
    /// This is the extracted core of the former monolithic loop in handle_chat_completion (Task 280).
    /// `handle_chat_completion` is now a thin coordinator.
    pub async fn run(
        &mut self,
        agent: &GrokAcpAgent,
        session_id: &crate::acp::protocol::SessionId,
        event_sender: Option<&tokio::sync::mpsc::UnboundedSender<SessionUpdate>>,
        permission_bridge: Option<&Arc<PermissionBridge>>,
        local_always_allow: &std::collections::HashSet<String>,
        _start_time: std::time::Instant,
    ) -> Result<String> {
        // NOTE: tool definitions come from `self.tool_defs`, which starts as
        // the core toolset and grows as the model unlocks tools via
        // `tool_search` (see `unlock_tools_from_search`).
        loop {
            // Task 221: Cancellation check (still owned by agent for now)
            if agent.is_cancelled(&session_id.0).await {
                agent.clear_cancellation_flag(&session_id.0).await;
                info!("🛑 Prompt cancelled for session {}", session_id.0);
                return Ok("Request cancelled by user.".to_string());
            }

            if self.should_stop_loop() {
                return Err(anyhow!(
                    "Max tool loop iterations reached ({}). Consider increasing acp.max_tool_loop_iterations.",
                    self.max_loops
                ));
            }

            let current_loop = self.next_loop();
            if current_loop == (self.max_loops as f32 * 0.8) as u32 {
                warn!(
                    "Tool loop approaching limit: {}/{}",
                    current_loop, self.max_loops
                );
            }

            let loop_start = std::time::Instant::now();
            info!("🔄 Tool loop iteration {}/{}", current_loop, self.max_loops);

            self.reapply_trims(&agent.config);

            // === Cobble Jr context-control: build_prompt_with_delta + pruning + compression ===
            // Optimizer is now wired into the hot path.
            // NOTE: `build_prompt_with_delta` treats its last argument as an
            // allow-list and DROPS every named tool not in it. An empty list
            // therefore removed all tools (the ACP "announces but never calls"
            // bug). Pass the names of the tools we actually want to keep.
            let keep_names: Vec<String> = self
                .tool_defs
                .iter()
                .filter_map(|t| {
                    t.get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(|n| n.as_str())
                        .map(str::to_string)
                })
                .collect();
            let keep_refs: Vec<&str> = keep_names.iter().map(String::as_str).collect();

            let (delta, optimized_tools) =
                build_prompt_with_delta(None, "", false, self.tool_defs.clone(), &keep_refs);
            let mut tools_for_call = optimized_tools;

            for schema in &mut tools_for_call {
                let _ = compress_schema(schema);
            }

            // Per-turn metrics (core vs active vs full) as requested
            let core_len = crate::tools::registry::get_core_tool_definitions().len();
            let active_len = tools_for_call.len();
            let full_len = crate::tools::registry::get_full_tool_definitions().len();
            info!(
                "🛠️  Tool schemas this turn: core={} | active={} | full_registry={} | delta={}",
                core_len,
                active_len,
                full_len,
                delta.description()
            );

            self.tool_defs = tools_for_call.clone();

            // Busy indicator for Zed / ACP client so it knows we are not hung
            if let Some(sender) = event_sender {
                emit_context_and_status(
                    agent,
                    sender,
                    &self.messages,
                    &self.model,
                    &self.thinking_mode,
                    true, // is_generating = true → ⏳ busy spinner
                );
            }

            // === Task 454: Inject multi-slot /replace memory (JAZ-style short-term memory) ===
            // Serialize the named + indexed slots and inject as a high-priority system message.
            // This gives the LLM explicit, addressable working memory (plan, working, context, errors, mem.N).
            // The slots are kept small by compaction (Task 453) → big context cost savings.
            {
                let mut sessions = agent.sessions.write().await;
                if let Some(session) = sessions.get_mut(&session_id.0) {
                    let mem_section = session.memory.serialize_for_prompt(&[]);
                    if !mem_section.trim().is_empty() {
                        // Prepend (or replace) a dedicated memory system block so the model sees it early.
                        // We keep only one active memory block to avoid duplication.
                        if let Some(existing_idx) = self.messages.iter().position(|m| {
                            m.get("role") == Some(&json!("system"))
                                && m.get("content")
                                    .and_then(|c| c.as_str())
                                    .is_some_and(|s| s.contains("## Memory Slots"))
                        }) {
                            self.messages.remove(existing_idx);
                        }

                        let memory_msg = json!({
                            "role": "system",
                            "content": format!(
                                "## Active Short-Term Memory (/replace slots)\n\
                                 \n\
                                 **CRITICAL WORKING MEMORY SYSTEM**\n\
                                 You have explicit, addressable short-term memory slots.\n\
                                 These are the ONLY way to maintain state across tool calls and turns.\n\
                                 \n\
                                 **Available slots (use exactly these names):**\n\
                                 - `plan` — High-level goals, architecture decisions, current plan. **Highest priority**. Rarely compact. Update when goals change.\n\
                                 - `working` — Current task scratchpad. What you are doing RIGHT NOW. Update after every significant action.\n\
                                 - `context` — Retrieved facts, code snippets, file contents you may need again.\n\
                                 - `errors` — Recent failures, diagnostics, stack traces. High signal for debugging.\n\
                                 - `mem.0` … `mem.5` — Rolling short-term history. Use when you want to remember recent steps without polluting working.\n\
                                 \n\
                                 **How to update:**\n\
                                 Call the `replace_memory_slot` tool **or** use the slash command `/replace[slot] content`\n\
                                 Example: replace_memory_slot with slot=\"plan\", content=\"Refactor auth to use JWT + refresh tokens\"\n\
                                 \n\
                                 **Best practices:**\n\
                                 1. After every major step, update `working` with a 1-2 sentence summary of what you just did + current state.\n\
                                 2. When you discover a stable architectural decision or repeated fact, put it in `plan` or `context`.\n\
                                 3. On failures, always record the key error in `errors`.\n\
                                 4. Use `mem.N` slots for step-by-step history when the main context would get too long.\n\
                                 5. Keep slots short — the system will compact them automatically.\n\
                                 6. Stable long-lived knowledge may be promoted to permanent OKF storage (you will see a reference left behind).\n\
                                 \n\
                                 **Current slot contents:**\n\n{}",
                                mem_section
                            )
                        });
                        // Insert right after the first system message (if any) so it is prominent but after persona.
                        let insert_pos = if self
                            .messages
                            .first()
                            .and_then(|m| m.get("role"))
                            .and_then(|r| r.as_str())
                            == Some("system")
                        {
                            1
                        } else {
                            0
                        };
                        self.messages.insert(insert_pos, memory_msg);
                    }
                }
            }

            // Use extracted retrying API caller (Task 280.2)
            let response_with_finish = perform_api_call_with_retries(agent, self).await?;

            // Task 463: feed the *real* API-reported token counts into the
            // per-session ContextBudget (delta-prompting thresholds and spend
            // tracking now run on real numbers, not the 4-chars-per-token
            // estimate).  Best-effort: never fail the turn on a budget error.
            if let Some(usage) = &response_with_finish.usage {
                let mut sessions = agent.sessions.write().await;
                if let Some(session) = sessions.get_mut(&session_id.0) {
                    let _ = session
                        .token_budget
                        .record_usage(usage.prompt_tokens, usage.completion_tokens);
                }
            }

            let api_duration = std::time::Instant::now() - loop_start;
            info!("✅ Grok API responded in {:?}", api_duration);

            let response_msg = response_with_finish.message;
            let finish_reason = response_with_finish.finish_reason.as_deref();
            let thinking_content = response_with_finish.thinking_content;

            // === CoT RADIOACTIVE ISOTOPE RULE (strict policy) ===
            // Chain-of-thought / reasoning_content / thinking_content is NEVER stored,
            // NEVER sent back in future prompts, NEVER included in any history/context/memory.
            // Only for immediate one-shot UI emission, then dropped.
            use crate::cot_guard::{clean_and_assert_no_cot, debug_assert_no_cot_in_messages};

            let clean_msg_for_history =
                clean_and_assert_no_cot(serde_json::to_value(&response_msg)?);

            // Emit thinking if present (Task 280.4) — display only, not in history
            // Respect per-session /cot override (falls back to global config.acp.stream_thinking)
            let stream_thinking = agent.should_stream_thinking(session_id).await;
            if let Some(ref tc) = thinking_content
                && stream_thinking
                && let Some(sender) = event_sender
            {
                let blk = crate::acp::protocol::ThinkingBlockUpdate::new(tc, false);
                let _ = sender.send(crate::acp::protocol::SessionUpdate::ThinkingBlockUpdate(
                    blk,
                ));
            }

            // Push ONLY the clean message (no CoT) into the history that will be sent to the model
            // The debug_assert inside clean_and_assert_no_cot will panic in dev builds if CoT leaked.
            self.messages.push(clean_msg_for_history);

            // Extra belt-and-suspenders guard right before the next API call in the loop
            debug_assert_no_cot_in_messages(&self.messages);

            let has_tool_calls = response_msg
                .tool_calls
                .as_ref()
                .map(|tc| !tc.is_empty())
                .unwrap_or(false);

            let response_text = content_to_string(response_msg.content.as_ref());

            if !has_tool_calls {
                info!("✨ Chat completion finished ({} loops)", current_loop);

                // Final response construction: thinking_content is used ONLY for display.
                // It is deliberately NOT appended to any persistent messages or context.
                let final_response = if let Some(tc) = thinking_content {
                    let stream_thinking = agent.should_stream_thinking(session_id).await;
                    if stream_thinking && let Some(sender) = event_sender {
                        let blk = crate::acp::protocol::ThinkingBlockUpdate::new(&tc, true);
                        let _ = sender.send(
                            crate::acp::protocol::SessionUpdate::ThinkingBlockUpdate(blk),
                        );
                    }
                    format!(
                        "<details><summary>🧠 Thinking…</summary>\n\n{}\n\n</details>\n\n{}",
                        tc, response_text
                    )
                } else {
                    response_text
                };

                // Final sync (Task 269 message ownership)
                {
                    let mut sessions = agent.sessions.write().await;
                    if let Some(s) = sessions.get_mut(&session_id.0) {
                        s.messages = std::mem::take(&mut self.messages);
                        s.bayes_engine = self.local_bayes.clone();
                        for name in &self.newly_always_allowed {
                            s.always_allow.insert(name.clone());
                        }
                        s.last_activity = std::time::Instant::now();
                    }
                }

                if let Some(sender) = event_sender {
                    emit_context_and_status(
                        agent,
                        sender,
                        &self.messages,
                        &self.model,
                        &self.thinking_mode,
                        false,
                    );
                }

                return Ok(final_response);
            }

            // Process tools using extracted function (Task 280.2 + 280.5)
            let Some(tool_calls) = response_msg.tool_calls.as_ref() else {
                // early return path
                {
                    let mut sessions = agent.sessions.write().await;
                    if let Some(s) = sessions.get_mut(&session_id.0) {
                        s.messages = std::mem::take(&mut self.messages);
                        s.bayes_engine = self.local_bayes.clone();
                        for name in &self.newly_always_allowed {
                            s.always_allow.insert(name.clone());
                        }
                    }
                }
                if let Some(sender) = event_sender {
                    emit_context_and_status(
                        agent,
                        sender,
                        &self.messages,
                        &self.model,
                        &self.thinking_mode,
                        false,
                    );
                }
                return Ok(response_text);
            };

            info!("🛠️  Processing {} tool calls", tool_calls.len());

            // Wire sub-agent role tracking for status bar icons (context graph + shoulder icons)
            // Only add while the agent is actually running. We will remove it after the tool batch.
            for tc in tool_calls {
                let fname = &tc.function.name;
                if fname == "spawn_agent" || fname == "fork_agent" || fname == "delegate_plan_step"
                {
                    if let Ok(args) = serde_json::from_str::<Value>(&tc.function.arguments) {
                        let role = infer_sub_agent_role(&args);
                        {
                            let mut guard = agent.sessions.write().await;
                            if let Some(s) = guard.get_mut(&session_id.0) {
                                if !s.active_agents.contains(&role) {
                                    s.active_agents.push(role.clone());
                                }
                            }
                        }
                        // Immediately refresh status bar so the icon appears while the sub-agent runs
                        if let Some(sender) = event_sender {
                            emit_context_and_status(
                                agent,
                                sender,
                                &self.messages,
                                &self.model,
                                &self.thinking_mode,
                                true,
                            );
                        }
                    }
                }
            }

            process_tool_calls(
                agent,
                session_id,
                tool_calls,
                self,
                event_sender,
                permission_bridge,
                local_always_allow,
            )
            .await?;

            // Emit live updates (Task 280.4)
            if let Some(sender) = event_sender {
                emit_context_and_status(
                    agent,
                    sender,
                    &self.messages,
                    &self.model,
                    &self.thinking_mode,
                    true,
                );
            }

            // Re-sync active_agents from the real AgentManager so icons (👀 reviewer, etc.)
            // stay visible while the sub-agent is actually Running.
            // Only clear roles that are no longer running.
            {
                let manager = crate::tools::agent_tools::get_agent_manager();
                let still_running: std::collections::HashSet<String> =
                    manager.running_roles().await.into_iter().collect();

                let mut guard = agent.sessions.write().await;
                if let Some(s) = guard.get_mut(&session_id.0) {
                    s.active_agents.retain(|r| still_running.contains(r));
                    // If a spawn just happened in this batch, the role should still be there
                    // from the pre-processing step above.
                }
            }

            // Early stop if model said stop after tools
            if finish_reason == Some("stop") || finish_reason == Some("end_turn") {
                info!("✅ Model flagged stop after tools — returning");
                if let Some(sender) = event_sender {
                    emit_context_and_status(
                        agent,
                        sender,
                        &self.messages,
                        &self.model,
                        &self.thinking_mode,
                        false,
                    );
                }
                {
                    let mut sessions = agent.sessions.write().await;
                    if let Some(s) = sessions.get_mut(&session_id.0) {
                        s.messages = std::mem::take(&mut self.messages);
                        s.bayes_engine = self.local_bayes.clone();
                        for name in &self.newly_always_allowed {
                            s.always_allow.insert(name.clone());
                        }
                        s.active_agents.clear();
                    }
                }
                return Ok(String::new());
            }
        }
    }
}

/// Performs one model call with Starlink-aware retries.
/// Now uses the unified `RetryPolicy` (Task 287) for consistent backoff.
pub async fn perform_api_call_with_retries(
    agent: &GrokAcpAgent,
    turn: &ChatTurn,
) -> Result<crate::MessageWithFinishReason> {
    use crate::utils::network::RetryPolicy;

    // Build policy from config when possible; fall back to Starlink defaults.
    let policy = if agent.config.network.starlink_optimizations {
        RetryPolicy::from_config(&agent.config.network)
    } else {
        RetryPolicy::default_starlink()
    };

    let mut attempt = 0u32;

    loop {
        attempt += 1;

        // Use the (already optimized via build_prompt_with_delta) tool_defs on the turn.
        // The optimizer ran at the top of the loop and updated self.tool_defs.
        match agent
            .get_router()?
            .chat_completion_with_history(
                &turn.messages,
                turn.temperature,
                turn.max_tokens,
                &turn.model,
                Some(turn.tool_defs.clone()),
                turn.thinking_mode.as_api_str(),
            )
            .await
        {
            Ok(resp) => return Ok(resp),
            Err(e) => {
                // Prompt-too-long is not retriable.
                let raw = e.to_string();
                let lower = raw.to_lowercase();
                if lower.contains("maximum prompt length")
                    || lower.contains("prompt length")
                    || (lower.contains("invalid argument") && lower.contains("token"))
                {
                    let current_est = estimate_tokens(&turn.messages);
                    return Err(anyhow!(
                        "Context window overflow — estimated ~{} tokens.\n\
                         Use /clear or reduce max_history_messages / max_tool_result_chars.",
                        current_est
                    ));
                }

                let is_retriable = policy.should_retry(attempt.saturating_sub(1), &e)
                    || lower.contains("timeout")
                    || lower.contains("timed out")
                    || lower.contains("reset")
                    || lower.contains("connection")
                    || lower.contains("network error")
                    || lower.contains("error sending request");

                if is_retriable && attempt <= policy.max_retries {
                    let delay = policy.delay_for_attempt(attempt.saturating_sub(1));

                    let err_kind = if lower.contains("timeout") || lower.contains("timed out") {
                        format!("TIMEOUT (real={})", agent.config.timeout_secs)
                    } else {
                        "NETWORK DROP".to_string()
                    };

                    warn!(
                        "API retry {}/{} [{}]: {}. Waiting {:?}...",
                        attempt, policy.max_retries, err_kind, e, delay
                    );
                    tokio::time::sleep(delay).await;
                    continue;
                } else {
                    let tip = if lower.contains("timeout") {
                        format!(
                            "\n(real timeout={}s; grok_api bug reports '30s')",
                            agent.config.timeout_secs
                        )
                    } else {
                        String::new()
                    };
                    return Err(anyhow!("{}{}", e, tip));
                }
            }
        }
    }
}

/// Process a batch of tool calls for one assistant response.
/// This is the heart of the tool loop (Task 280.2 + 280.5).
/// Unlock tools matching a `tool_search` query so the model can call them.
///
/// Only the core toolset is sent to the model by default (see
/// [`crate::tools::registry::CORE_TOOL_NAMES`]); when the model searches for
/// more capabilities, the matching definitions are appended to this turn's
/// `tool_defs` for all subsequent API calls. Returns the number of newly
/// added tool definitions.
fn unlock_tools_from_search(args: &Value, turn: &mut ChatTurn) -> usize {
    let Some(query) = args.get("query").and_then(|q| q.as_str()) else {
        return 0;
    };
    if query.trim().is_empty() {
        return 0;
    }
    let names = crate::tools::registry::search_tool_names(query);
    if names.is_empty() {
        return 0;
    }
    let name_refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    let defs = crate::tools::registry::get_tool_definitions_by_names(&name_refs);
    let existing: std::collections::HashSet<String> = turn
        .tool_defs
        .iter()
        .filter_map(|v| {
            v.get("function")?
                .get("name")?
                .as_str()
                .map(|s| s.to_string())
        })
        .collect();
    let mut added = 0;
    for d in defs {
        let name = d
            .get("function")
            .and_then(|f| f.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or("");
        if !existing.contains(name) {
            turn.tool_defs.push(d);
            added += 1;
        }
    }
    if added > 0 {
        info!("🔓 Unlocked {} tool(s) via tool_search '{}'", added, query);
    }
    added
}

/// Apply the on-demand unlock after a tool executes.
///
/// In core-toolset mode the model is promised that `tool_search` results
/// become callable for the rest of the session. This appends the matching
/// definitions to the turn's `tool_defs` and returns a confirmation note to
/// include in the tool result (empty string when nothing was unlocked or the
/// executed tool wasn't `tool_search`).
fn apply_search_unlock(function_name: &str, args: &Value, turn: &mut ChatTurn) -> String {
    if function_name != "tool_search" {
        return String::new();
    }
    let added = unlock_tools_from_search(args, turn);
    if added > 0 {
        format!(
            "\n\n[{} tool(s) unlocked — you can call them for the rest of this session.]",
            added
        )
    } else {
        String::new()
    }
}

pub async fn process_tool_calls(
    agent: &GrokAcpAgent,
    session_id: &crate::acp::protocol::SessionId,
    tool_calls: &[grok_api::ToolCall],
    turn: &mut ChatTurn,
    event_sender: Option<&tokio::sync::mpsc::UnboundedSender<SessionUpdate>>,
    permission_bridge: Option<&Arc<PermissionBridge>>,
    local_always_allow: &std::collections::HashSet<String>,
) -> Result<()> {
    // Task 465: tool results are truncated at the single append point
    // (tool_result_capped) using the configured cap.
    let max_tool_chars = agent.config.acp.max_tool_result_chars;
    for (idx, tool_call) in tool_calls.iter().enumerate() {
        let tool_start = std::time::Instant::now();
        let function_name = &tool_call.function.name;
        let args: Value = serde_json::from_str(&tool_call.function.arguments)?;

        info!("Tool {}/{}: {}", idx + 1, tool_calls.len(), function_name);

        // Emit ACP protocol ToolCall start (different struct from grok_api::ToolCall)
        if let Some(sender) = event_sender {
            let evt = ProtocolToolCall {
                tool_call_id: tool_call.id.clone(),
                title: format!("Running tool: {}", function_name),
                kind: Some(crate::acp::protocol::ToolKind::Execute),
                status: Some(ToolCallStatus::InProgress),
                raw_input: Some(args.clone()),
                raw_output: None,
                locations: None,
                content: None,
            };
            let _ = sender.send(SessionUpdate::ToolCall(evt));
        }

        // before_tool hooks
        {
            let hooks = agent.get_hook_manager().read().await;
            if !hooks.execute_before_tool(function_name, &args)? {
                turn.messages
                    .push(crate::utils::messages::tool_result_capped(
                        &tool_call.id,
                        "Tool execution blocked by hook.",
                        max_tool_chars,
                    ));
                continue;
            }
        }

        // === PERMISSION GATE (Task 280.5) ===
        let needs_permission = agent.config.acp.require_permission
            && !local_always_allow.contains(function_name.as_str())
            && !turn.newly_always_allowed.contains(function_name);

        if needs_permission && let Some(bridge) = permission_bridge {
            let req_id = uuid::Uuid::new_v4().to_string();
            let params = crate::acp::protocol::RequestPermissionParams::new(
                session_id.clone(),
                tool_call.id.clone(),
                Some(format!("Run {}", function_name)),
                Some(crate::acp::protocol::ToolKind::Execute),
            );

            let (tx, rx) = oneshot::channel();
            if bridge.outbound.send((req_id, params, tx)).is_ok() {
                let timeout =
                    std::time::Duration::from_secs(agent.config.acp.permission_timeout_secs);
                match tokio::time::timeout(timeout, rx).await {
                    Ok(Ok(outcome)) => {
                        if outcome.is_cancelled() {
                            turn.messages
                                .push(crate::utils::messages::tool_result_capped(
                                    &tool_call.id,
                                    "User rejected the tool execution.",
                                    max_tool_chars,
                                ));
                            continue;
                        }
                        if outcome.is_always_allow() {
                            turn.newly_always_allowed.push(function_name.clone());
                        }
                    }
                    Ok(Err(_)) => return Err(anyhow!("Permission bridge closed")),
                    Err(_) => {
                        let secs = agent.config.acp.permission_timeout_secs;
                        return Err(anyhow!("Timed out waiting for permission ({}s)", secs));
                    }
                }
            }
        }
        // === END PERMISSION GATE ===

        // Execute via unified registry
        let policy = agent.get_security().get_policy();
        let ctx = tools::ToolContext::new(policy);

        let mut augmented = args.clone();
        if function_name == "run_shell_command" {
            let shell_timeout = agent.config.tools.shell.command_timeout_secs;
            if shell_timeout > 0 && augmented.get("timeout_secs").is_none() {
                augmented["timeout_secs"] = json!(shell_timeout);
            }
        }

        let result = tools::execute_tool(function_name, &augmented, &ctx).await;

        // Wire up tool_search unlock (was dead code after extraction).
        // The tool itself returns a human-readable list; this side-effect
        // appends the actual tool definitions to turn.tool_defs for the
        // remainder of the turn (and future turns in the session).
        if function_name == "tool_search" {
            let _added = unlock_tools_from_search(&args, turn);
        }
        // === ON-DEMAND UNLOCK (core-toolset mode) ===
        // Without this, `tool_search` results are never appended to
        // `turn.tool_defs`, so the model can discover tools it can never
        // actually invoke.
        let unlock_note = apply_search_unlock(function_name, &args, turn);

        let (content, status) = match result {
            Ok(s) => {
                info!(
                    "Tool {} completed in {:?}",
                    function_name,
                    tool_start.elapsed()
                );
                {
                    let mut guard = agent.sessions.write().await;
                    if let Some(s) = guard.get_mut(&session_id.0) {
                        s.dna.update_from_tool_result(true, function_name);
                    }
                }
                (format!("{}{}", s, unlock_note), ToolCallStatus::Completed)
            }
            Err(e) => {
                warn!("Tool {} failed: {}", function_name, e);
                turn.local_bayes.update_from_tool_failure();

                {
                    let mut guard = agent.sessions.write().await;
                    if let Some(s) = guard.get_mut(&session_id.0) {
                        s.dna.update_from_tool_result(false, function_name);
                    }
                }

                let mut err = format!("Error executing {}: {}", function_name, e);
                if turn.local_bayes.is_low_confidence() {
                    err.push_str("\n\n[System Note: Low confidence after failure. Consider asking user or changing approach.]");
                }
                (err, ToolCallStatus::Failed)
            }
        };

        // Clone once for the auto-memory update block below (which runs
        // unconditionally after the final_tool_content decision).  We keep the
        // original `content` for the move into final_tool_content in the
        // non-replace path.
        let content_for_memory = content.clone();

        // Emit update
        if let Some(sender) = event_sender {
            let update = ToolCallUpdate {
                tool_call_id: tool_call.id.clone(),
                kind: None,
                status: Some(status),
                locations: None,
                content: Some(vec![crate::acp::protocol::ToolCallContent::Content(
                    crate::acp::protocol::ToolCallContentInner {
                        content: crate::acp::protocol::ContentBlock::Text(
                            crate::acp::protocol::TextContent::new(content.clone()),
                        ),
                    },
                )]),
            };
            let _ = sender.send(SessionUpdate::ToolCallUpdate(update));
        }

        // after_tool hooks
        {
            let hooks = agent.get_hook_manager().read().await;
            hooks.execute_after_tool(function_name, &args, &content)?;
        }

        // Special handling for the replace_memory_slot tool: actually apply the update
        // to the session's MemoryManager so the change is visible in the next prompt injection.
        let final_tool_content = if function_name == "replace_memory_slot" {
            // Parse the original args (we already have `args`)
            let slot = args
                .get("slot")
                .and_then(|v| v.as_str())
                .unwrap_or("working");
            let content_arg = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
            let mode = args
                .get("mode")
                .and_then(|v| v.as_str())
                .unwrap_or("replace");

            match agent
                .replace_memory_slot(session_id, slot, content_arg, mode)
                .await
            {
                Ok(success_msg) => {
                    info!(
                        "Applied explicit replace_memory_slot for {}: {}",
                        slot, success_msg
                    );
                    success_msg
                }
                Err(e) => {
                    warn!("Failed to apply replace_memory_slot for {}: {}", slot, e);
                    format!("Failed to update memory slot '{}': {}", slot, e)
                }
            }
        } else {
            content.clone()
        };

        turn.messages
            .push(crate::utils::messages::tool_result_capped(
                &tool_call.id,
                final_tool_content,
                max_tool_chars,
            ));

        // === Task 454: Auto-update multi-slot /replace memory from tool results ===
        // This implements the JAZ-style "LLM acts → sees result → memory updated → next turn"
        // Keeps short-term memory fresh and bounded (compaction + token budgets).
        {
            let mut sessions = agent.sessions.write().await;
            if let Some(session) = sessions.get_mut(&session_id.0) {
                let mem = &mut session.memory;

                // Always update "working" with a compact summary of the latest action + result.
                let working_update = format!(
                    "Action: {}\nResult (truncated):\n{}",
                    function_name,
                    content_for_memory.chars().take(600).collect::<String>()
                );
                let _ = mem.update_slot("working", working_update);

                // On failure, capture in the dedicated errors slot (high signal for next planning).
                if matches!(status, ToolCallStatus::Failed) {
                    let err_update = format!(
                        "{} failed: {}",
                        function_name,
                        content_for_memory.chars().take(400).collect::<String>()
                    );
                    let _ = mem.update_slot("errors", err_update);
                }

                // Occasionally roll recent working into the rolling context slots (mem.N).
                // This gives the model a lightweight history without bloating the main context.
                if mem.total_tokens() > mem.config.indexed_max_tokens * 2 {
                    // Find the next mem.N slot or reuse the oldest
                    for i in 0..mem.config.indexed_slots {
                        let name = format!("mem.{}", i);
                        if let Some(slot) = mem.get_slot(&name) {
                            if slot.content.trim().is_empty() || i == mem.config.indexed_slots - 1 {
                                let summary = format!(
                                    "Recent step: {}",
                                    content_for_memory.chars().take(200).collect::<String>()
                                );
                                let _ = mem.update_slot(&name, summary);
                                break;
                            }
                        }
                    }
                }

                // Trigger compaction to keep total context cost low (core money-saving feature).
                let _ = mem.compact_all();
            }
        }

        // Final-answer guard (helps prevent max-loop)
        turn.messages.push(json!({
            "role": "system",
            "content": "Tool result received. Produce your final answer now. Do NOT call any more tools unless the user explicitly asks for additional actions."
        }));
    }

    Ok(())
}

/// Infer a sub-agent role from spawn/fork args for status bar icons.
/// Looks at explicit role, system_prompt, model name, or task text.
/// This is pub(crate) so agent_tools can use a similar helper when spawning.
pub(crate) fn infer_sub_agent_role(args: &Value) -> String {
    // explicit role (if someone passes it)
    if let Some(r) = args.get("role").and_then(|v| v.as_str()) {
        return r.to_string();
    }

    // from system_prompt / persona
    if let Some(sys) = args.get("system_prompt").and_then(|v| v.as_str()) {
        let l = sys.to_lowercase();
        if l.contains("planner") || l.contains("plan") {
            return "planner".into();
        }
        if l.contains("coder") || l.contains("write code") || l.contains("implement") {
            return "coder".into();
        }
        if l.contains("research") || l.contains("explorer") {
            return "researcher".into();
        }
        if l.contains("reviewer")
            || l.contains("code review")
            || (l.contains("review") && !l.contains("verif"))
        {
            return "reviewer".into();
        }
        if l.contains("verifier")
            || l.contains("verif")
            || l.contains("validate")
            || l.contains("run test")
        {
            return "verifier".into();
        }
        if l.contains("test") {
            return "verifier".into();
        } // default "test" to verifier
    }

    // model hint
    if let Some(m) = args.get("model").and_then(|v| v.as_str()) {
        let l = m.to_lowercase();
        if l.contains("coder") {
            return "coder".into();
        }
    }

    // from task description (most common path)
    if let Some(task) = args.get("task").and_then(|v| v.as_str()) {
        let l = task.to_lowercase();
        if l.contains("plan") || l.contains("architect") {
            return "planner".into();
        }
        if l.contains("code")
            || l.contains("implement")
            || l.contains("write")
            || l.contains("patch")
        {
            return "coder".into();
        }
        if l.contains("research")
            || l.contains("search")
            || l.contains("explore")
            || l.contains("find")
        {
            return "researcher".into();
        }
        if l.contains("verify") || l.contains("test") || l.contains("review") {
            return "verifier".into();
        }
    }

    // fork_agent has "tasks"
    if let Some(tasks) = args.get("tasks").and_then(|v| v.as_array()) {
        if let Some(first) = tasks.first().and_then(|v| v.as_str()) {
            let l = first.to_lowercase();
            if l.contains("plan") {
                return "planner".into();
            }
            if l.contains("code") {
                return "coder".into();
            }
            if l.contains("research") {
                return "researcher".into();
            }
        }
    }

    "agent".to_string()
}

/// Public helper for agent_tools.rs so it can infer a role when using the SubAgentConfig path.
pub fn infer_sub_agent_role_from_config(
    config: &crate::agent::config::SubAgentConfig,
    task: &str,
) -> String {
    let mut v = serde_json::json!({
        "task": task,
        "model": config.model,
    });

    // Always forward the explicit persona role if it's a meaningful one.
    // This is the most reliable path for reviewer(), coder(), etc.
    let role = &config.persona.role;
    if !role.is_empty() && role != "agent" {
        v["role"] = serde_json::Value::String(role.clone());
    }

    if let Some(sp) = &config.persona.system_prompt {
        v["system_prompt"] = serde_json::Value::String(sp.clone());
    }
    infer_sub_agent_role(&v)
}

/// Emit context + status bar updates (Task 280.4)
/// Pulls shoulder icons (👀 reviewer, 💻 coder, etc.) from the global
/// AgentManager for any currently Running sub-agents. This is the reliable
/// source of truth and makes icons appear even for reviewer agents.
pub fn emit_context_and_status(
    agent: &GrokAcpAgent,
    sender: &tokio::sync::mpsc::UnboundedSender<SessionUpdate>,
    messages: &[Value],
    model: &str,
    thinking_mode: &crate::config::ThinkingMode,
    is_generating: bool,
) {
    if !agent.config.acp.show_context_usage {
        return;
    }

    let usage = crate::acp::protocol::ContextUsageUpdate::new(
        estimate_tokens(messages),
        model_context_budget(
            model,
            agent.config.acp.max_context_tokens,
            agent.config.acp.grok4_max_context_tokens,
        ),
        messages.len(),
    );
    let _ = sender.send(SessionUpdate::ContextUsageUpdate(usage));

    let current = estimate_tokens(messages);
    let max = model_context_budget(
        model,
        agent.config.acp.max_context_tokens,
        agent.config.acp.grok4_max_context_tokens,
    );

    // Compression threshold marker: use 75% of context as a reasonable "compress point"
    let compress_at = (max as f64 * 0.75) as usize;

    // === THE FIX FOR 👀 REVIEWER (and other) ICONS ===
    // Use the global AgentManager as the authoritative source.
    // Only Running agents contribute icons.
    let agent_icons: Vec<String> = {
        let manager = crate::tools::agent_tools::get_agent_manager();
        // We can't easily await here in all call sites, so we use a blocking
        // read on the roles that are currently marked Running.
        // For ACP this is fine because the manager is updated synchronously
        // on spawn/complete.
        // In practice the roles are small.
        //
        // Note: We use tokio::task::block_in_place + Handle::current().block_on
        // instead of futures::executor because we only depend on tokio (not the
        // full "futures" crate).
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                manager
                    .running_roles()
                    .await
                    .into_iter()
                    .map(|role| crate::acp::status_bar::icon_for_agent_role(&role).to_string())
                    .collect()
            })
        })
    };

    let state = StatusBarState {
        model: model.to_string(),
        thinking_mode: thinking_mode.as_api_str().unwrap_or("off").to_string(),
        current_tokens: current,
        max_tokens: max,
        context_percent: if max > 0 {
            current as f32 / max as f32
        } else {
            0.0
        },
        is_generating,
        context_graph: crate::acp::status_bar::format_context_graph(current, max, compress_at),
        agent_icons,
    };
    agent.emit_status_bar(Some(sender), &state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool_name(v: &Value) -> &str {
        v.get("function")
            .and_then(|f| f.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or("<missing>")
    }

    fn test_turn() -> ChatTurn {
        ChatTurn::new(
            Vec::new(),
            "grok-4".to_string(),
            0.5,
            16_384,
            crate::config::ThinkingMode::default(),
            crate::bayes::BayesianEngine::new(),
            25,
        )
    }

    #[test]
    fn new_turn_starts_with_core_toolset() {
        let turn = test_turn();
        let names: Vec<&str> = turn.tool_defs.iter().map(tool_name).collect();
        assert!(
            names.contains(&"tool_search"),
            "core toolset must include tool_search, got {:?}",
            names
        );
        assert!(
            names.contains(&"read_file"),
            "core toolset must include read_file, got {:?}",
            names
        );
        assert!(
            !names.contains(&"cron_create"),
            "core toolset must NOT include niche tools like cron_create"
        );
    }

    #[test]
    fn unlock_tools_from_search_adds_matches() {
        let mut turn = test_turn();
        let before = turn.tool_defs.len();
        let added = unlock_tools_from_search(&json!({"query": "cron"}), &mut turn);
        assert!(added > 0, "expected at least one tool unlocked for 'cron'");
        assert_eq!(turn.tool_defs.len(), before + added);
        let names: Vec<&str> = turn.tool_defs.iter().map(tool_name).collect();
        assert!(
            names.contains(&"cron_create"),
            "cron_create should be unlocked, got {:?}",
            names
        );
    }

    #[test]
    fn unlock_tools_from_search_is_idempotent() {
        let mut turn = test_turn();
        let args = json!({"query": "cron"});
        let first = unlock_tools_from_search(&args, &mut turn);
        let after_first = turn.tool_defs.len();
        let second = unlock_tools_from_search(&args, &mut turn);
        assert_eq!(second, 0, "second unlock should add nothing new");
        assert_eq!(turn.tool_defs.len(), after_first);
        assert!(first > 0);
    }

    #[test]
    fn unlock_tools_from_search_handles_empty_and_missing_query() {
        let mut turn = test_turn();
        let before = turn.tool_defs.len();
        assert_eq!(
            unlock_tools_from_search(&json!({"query": ""}), &mut turn),
            0
        );
        assert_eq!(unlock_tools_from_search(&json!({}), &mut turn), 0);
        assert_eq!(
            unlock_tools_from_search(&json!({"query": "no_such_tool_xyz"}), &mut turn),
            0
        );
        assert_eq!(turn.tool_defs.len(), before, "no tools should be added");
    }

    #[test]
    fn apply_search_unlock_wires_tool_search_into_tool_defs() {
        // Regression test: `unlock_tools_from_search` existed but was never
        // called from the live tool loop, so discovered tools stayed
        // uncallable. `apply_search_unlock` is the wiring — it must grow
        // `tool_defs` for tool_search calls and stay a no-op otherwise.
        let mut turn = test_turn();
        let before = turn.tool_defs.len();
        let note = apply_search_unlock("tool_search", &json!({"query": "cron"}), &mut turn);
        assert!(
            turn.tool_defs.len() > before,
            "tool_search must append unlocked definitions to tool_defs"
        );
        assert!(
            !note.is_empty(),
            "tool result should confirm the unlock to the model"
        );
        let names: Vec<&str> = turn.tool_defs.iter().map(tool_name).collect();
        assert!(names.contains(&"cron_create"), "got {:?}", names);
    }

    #[test]
    fn apply_search_unlock_ignores_other_tools() {
        let mut turn = test_turn();
        let before = turn.tool_defs.len();
        let note = apply_search_unlock("read_file", &json!({"query": "cron"}), &mut turn);
        assert_eq!(
            turn.tool_defs.len(),
            before,
            "non-search tools must not unlock"
        );
        assert!(note.is_empty(), "no confirmation note for non-search tools");
    }
}
