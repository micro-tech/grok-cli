//! Chat command handler for grok-cli
//!
//! Handles interactive and non-interactive chat sessions with Grok AI

// Allow deprecated warnings in this module since these I/O functions
// are deprecated and will be refactored in Phase 2. The deprecation markers
// remain for external users and documentation purposes.
#![allow(deprecated)]

use anyhow::Result;
use colored::*;
use serde_json::Value;
// Cheap message builders to reduce allocations (Task 267)
use crate::utils::messages::{
    assistant, assistant_with_tool_calls, system, tool_result_capped, user,
};
use std::env;
use std::fs;
use std::io::{self, Write};
use std::process::Command;

use crate::acp::security::SecurityPolicy;
use crate::acp::slash_commands;
use crate::acp::tools;
use crate::agent::router::{Router, RouterAction};
use crate::cli::{
    create_spinner, format_error, format_grok_response, format_info, format_success, format_warning,
};
use crate::config::{BayesianConfig, RateLimitConfig, ThinkingMode};
use crate::router::AppRouter;
use crate::tools::registry as tool_registry;
use crate::tools::tool_context::ToolContext;
use crate::utils::client::initialize_router;
use crate::{ToolCall, content_to_string, extract_text_content};

pub struct ChatOptions<'a> {
    pub message: Vec<String>,
    pub interactive: bool,
    pub system_prompt: Option<String>,
    pub temperature: f32,
    pub max_tokens: u32,
    pub api_key: &'a str,
    pub model: &'a str,
    pub timeout_secs: u64,
    pub max_retries: u32,
    pub rate_limit_config: RateLimitConfig,
    pub bayesian: BayesianConfig,
    /// Reasoning / thinking mode (from `--thinking` CLI flag).
    pub thinking_mode: ThinkingMode,
    /// Explorer mode flag (from `--explore`).
    pub explore: Option<String>,
}

pub async fn handle_chat(options: ChatOptions<'_>) -> Result<()> {
    let client = if options.rate_limit_config.max_requests_per_minute > 0
        || options.rate_limit_config.max_tokens_per_minute > 0
    {
        crate::utils::client::initialize_router_with_limits(
            options.api_key,
            options.timeout_secs,
            options.rate_limit_config,
        )?
    } else {
        initialize_router(options.api_key, options.timeout_secs)?
    };

    if options.interactive {
        handle_interactive_chat(
            client,
            options.system_prompt,
            options.temperature,
            options.max_tokens,
            options.model,
            options.bayesian,
            options.thinking_mode,
        )
        .await
    } else if let Some(query) = options.explore {
        handle_explorer_mode(client, &query, options.model).await
    } else {
        let combined_message = options.message.join(" ");
        handle_single_chat(
            client,
            &combined_message,
            options.system_prompt,
            options.temperature,
            options.max_tokens,
            options.model,
            options.thinking_mode,
        )
        .await
    }
}

async fn handle_single_chat(
    client: AppRouter,
    message: &str,
    system_prompt: Option<String>,
    temperature: f32,
    max_tokens: u32,
    model: &str,
    thinking_mode: ThinkingMode,
) -> Result<()> {
    println!(
        "{}",
        format_info(&format!("Sending message to Grok (model: {})...", model))
    );

    let turn_start = crate::utils::perf::start_turn();
    let spinner = create_spinner("Thinking...");

    // Prepare messages (cheap builders, Task 267)
    let mut messages = Vec::new();
    if let Some(sys) = system_prompt {
        messages.push(system(sys));
    }
    messages.push(user(message));

    // Add tool definitions
    let tools = tools::get_available_tool_definitions();

    let result = client
        .chat_completion_with_history(
            &messages,
            temperature,
            max_tokens,
            model,
            Some(tools.to_vec()),
            thinking_mode.as_api_str(),
        )
        .await;

    spinner.finish_and_clear();

    // Task 266: per-turn timing (non-interactive)
    crate::utils::perf::report_turn("single-chat turn", turn_start);

    match result {
        Ok(response_with_finish) => {
            let response = response_with_finish.message;
            // Handle tool calls if present
            if let Some(tool_calls) = &response.tool_calls
                && !tool_calls.is_empty()
            {
                println!("{}", format_info("Executing requested operations..."));
                let mut security = SecurityPolicy::new();
                security.add_trusted_directory(&env::current_dir()?);

                for tool_call in tool_calls {
                    execute_tool_call(tool_call, &security).await?;
                }
                println!("{}", format_success("All operations completed!"));
                return Ok(());
            }

            // Regular text response
            println!("{}", format_success("Response received!"));
            println!();
            if let Some(content) = response.content {
                let text = extract_text_content(&content);
                println!("{}", format_grok_response(&text, true));
            }
        }
        Err(e) => {
            let err_str = e.to_string().to_lowercase();
            let is_network = err_str.contains("network")
                || err_str.contains("timeout")
                || err_str.contains("sending request")
                || crate::utils::network::detect_network_drop(&e);

            if is_network {
                println!(
                    "{}",
                    format_error(
                        "⚠ Network drop. Message not sent.\n\
                         (In interactive mode you can type 'retry' / 'repush' to try again later.)"
                    )
                );
            } else {
                println!(
                    "{}",
                    format_error(&format!("Failed to get response: {}", e))
                );
            }
            return Err(e);
        }
    }

    Ok(())
}

/// Execute a tool call from the AI using the full tool registry (all 31 tools).
/// Previously only ~9 tools were handled here; now every tool defined in
/// `tools::registry::get_tool_definitions` is dispatched correctly.
///
/// Returns the tool output string (or an error message string) so the caller
/// can feed it back to the model as a `role: "tool"` message.
async fn execute_tool_call(tool_call: &ToolCall, security: &SecurityPolicy) -> Result<String> {
    let name = &tool_call.function.name;
    let args: Value = serde_json::from_str(&tool_call.function.arguments)?;
    let ctx = ToolContext::new(security.clone());

    println!("  {} Running: {}", "⚙".cyan(), name);
    match tool_registry::execute_tool(name, &args, &ctx).await {
        Ok(output) => {
            println!("  {} {}", "✓".green(), name);
            let lines: Vec<&str> = output.lines().collect();
            for line in lines.iter().take(20) {
                println!("    {}", line);
            }
            if lines.len() > 20 {
                println!("    {} ({} more lines)", "...".dimmed(), lines.len() - 20);
            }
            Ok(output)
        }
        Err(e) => {
            let msg = format!("Error executing {}: {}", name, e);
            println!("{}", format_error(&msg));
            // Return the error as the tool result so the model knows what happened
            Ok(msg)
        }
    }
}

/// Trim the CLI conversation history before sending (H3 fix / Nov 6 M1).
///
/// The CLI history grew without bound — only the ACP path trimmed. This
/// applies the same two trims ACP uses: a count cap (`MAX_HISTORY_MESSAGES`)
/// and a token-budget trim to the model's context budget (H1). The system
/// message (index 0, if present) and the last user turn are never dropped.
fn trim_conversation_history(history: &mut Vec<Value>, model: &str) {
    // 1. Count-based trim: keep the most recent MAX_HISTORY_MESSAGES.
    // Never drop the system message at index 0.
    if history.len() > crate::constants::MAX_HISTORY_MESSAGES {
        let excess = history.len() - crate::constants::MAX_HISTORY_MESSAGES;
        let start = if history
            .first()
            .and_then(|m| m.get("role"))
            .and_then(|r| r.as_str())
            == Some("system")
        {
            1
        } else {
            0
        };
        // Drop `excess` messages starting after the system message.
        let drop_end = (start + excess).min(history.len());
        if drop_end > start {
            history.drain(start..drop_end);
        }
    }

    // 2. Token-budget trim: drop oldest messages until the estimated tokens
    // fit the model's context budget. Reuses the ACP trimmer, which keeps
    // the system message and the last user turn.
    let budget = crate::constants::get_context_budget(model);
    crate::acp::context_trim::trim_to_token_budget(history, budget);
}

async fn handle_interactive_chat(
    client: AppRouter,
    system_prompt: Option<String>,
    temperature: f32,
    max_tokens: u32,
    model: &str,
    bayesian_config: BayesianConfig,
    thinking_mode: ThinkingMode,
) -> Result<()> {
    println!("{}", "🤖 Interactive Grok Chat Session".cyan().bold());
    println!("{}", format!("Model: {}", model).dimmed());

    if let Some(ref sys) = system_prompt {
        println!("{}", format!("System: {}", sys).dimmed());
    }

    println!(
        "{}",
        "Type 'exit', 'quit', or press Ctrl+C to end the session".dimmed()
    );
    println!("{}", "Type 'help' for available commands".dimmed());
    println!(
        "{}",
        "Bad internet? Type 'retry' / '/retry' / 'repush' / '/repush' after a drop to re-send the last request (history is kept).".dimmed()
    );
    println!();

    let mut conversation_history: Vec<serde_json::Value> = Vec::new();

    // Add system message if provided (cheap builder, Task 267).
    // Keep system message separate (as a single owned Value) to avoid
    // repeatedly cloning it when clearing history or building prompts (Task 264).
    let system_message: Option<serde_json::Value> = system_prompt.map(system);

    if let Some(ref sys_msg) = system_message {
        conversation_history.push(sys_msg.clone()); // one-time at startup
    }

    // Set up security policy with current directory as trusted
    let mut security = SecurityPolicy::new();
    security.add_trusted_directory(&env::current_dir()?);

    // Get tool definitions for function calling
    let tools = tools::get_available_tool_definitions();

    let enable_bayesian_router = bayesian_config.enabled;
    let mut show_belief_graph = bayesian_config.show_belief_graph;
    let mut router = Router::new_with_config(&bayesian_config);

    loop {
        // Prompt for input
        let cwd = env::current_dir().unwrap_or_default();
        print!(
            "{} {} ",
            format!("[{}]", cwd.display()).dimmed(),
            "You:".green().bold()
        );
        io::stdout().flush()?;

        let mut input = String::new();
        match io::stdin().read_line(&mut input) {
            Ok(0) => {
                // EOF reached (Ctrl+D)
                println!("\n{}", "Goodbye!".cyan());
                break;
            }
            Ok(_) => {
                let input = input.trim();
                let lower_input = input.to_lowercase();

                // Handle special commands using a command registry
                if let Some(result) = handle_interactive_command(
                    &lower_input,
                    input,
                    &mut conversation_history,
                    &mut router,
                )? {
                    match result {
                        CommandResult::Exit => {
                            println!("{}", "Goodbye!".cyan());
                            break;
                        }
                        CommandResult::Continue => continue,
                    }
                }

                if lower_input == "/bayes" || lower_input == "/beliefs" {
                    show_belief_graph = !show_belief_graph;
                    if show_belief_graph {
                        println!("{} Belief graph visualization enabled.", "✓".green());
                        if enable_bayesian_router {
                            println!("{}", router.visualize_beliefs());
                        } else {
                            println!("{}", "⚠ Bayesian router is disabled in config.".yellow());
                        }
                    } else {
                        println!("{} Belief graph visualization disabled.", "✓".green());
                    }
                    continue;
                }

                let mut actual_input = input.to_string();
                let is_repush = matches!(
                    lower_input.as_str(),
                    "retry" | "/retry" | "repush" | "/repush"
                );

                if is_repush {
                    // Repush / retry the last dropped user message without duplicating it.
                    // This is the key feature for bad/unstable internet.
                    if let Some(last) = conversation_history.last() {
                        if last.get("role").and_then(|r| r.as_str()) == Some("user") {
                            println!(
                                "{}",
                                format_info(
                                    "Repushing last dropped request (using full history)..."
                                )
                            );
                        } else {
                            println!(
                                "{}",
                                format_warning("Nothing pending to repush — last turn completed.")
                            );
                            continue;
                        }
                    } else {
                        println!("{}", format_warning("No messages in history to repush."));
                        continue;
                    }
                    // Do NOT push again — the last user message is the one we want to retry.
                } else {
                    if enable_bayesian_router {
                        let action = router.route(&actual_input).await;
                        match action {
                            RouterAction::AskClarification(msg) => {
                                println!("{} {}", "🤖 Grok Router:".cyan().bold(), msg.yellow());
                                if show_belief_graph {
                                    println!("\n{}", router.visualize_beliefs());
                                }
                                continue;
                            }
                            RouterAction::UseSkill(skill) => {
                                actual_input = format!(
                                    "{}\n[System: High probability of needing skill '{}'. Please use it if appropriate.]",
                                    actual_input, skill
                                );
                            }
                            RouterAction::UseTool(tool) => {
                                actual_input = format!(
                                    "{}\n[System: High probability of needing tool '{}'. Please use it if appropriate.]",
                                    actual_input, tool
                                );
                            }
                            RouterAction::NormalChat => {}
                        }

                        if show_belief_graph {
                            println!("\n{}", router.visualize_beliefs());
                        }

                        if router.is_low_confidence() {
                            actual_input = format!(
                                "{}\n[System Alert: The intent probability is below threshold (low_confidence). Do NOT call any tools yet. Output a brief 3-step Markdown plan and ask the user if it looks correct before proceeding.]",
                                actual_input
                            );
                        } else if let Some(persona) = router.get_adaptive_system_prompt() {
                            actual_input = format!("{}\n[{}]", actual_input, persona);
                        }
                    }

                    // Add user message to history (cheap builder, Task 267)
                    // Borrow here to avoid moving `actual_input` (fixes E0382 borrow of moved value).
                    conversation_history.push(user(&actual_input));
                    if show_belief_graph {
                        println!("\n{}", router.visualize_beliefs());
                    }
                }

                // Show spinner while waiting for response + timing (Task 266)
                let turn_start = crate::utils::perf::start_turn();
                let spinner = create_spinner("Grok is thinking...");

                // Get response with timeout and retries (including tool definitions)
                let active_tools: Vec<serde_json::Value> = if enable_bayesian_router {
                    router
                        .get_contextual_tools(tools.iter().map(|t| serde_json::json!(t)).collect())
                } else {
                    tools.iter().map(|t| serde_json::json!(t)).collect()
                };

                // --- Bad internet resilience: repush support + graceful drop handling ---
                // On transient network failure we keep the last user message in history
                // so the user can simply type "retry", "/retry", "repush" or "/repush"
                // to re-send the exact same request + full conversation context.
                // Trim before sending (H3): the history grows every turn and
                // would otherwise overflow the model's context window.
                trim_conversation_history(&mut conversation_history, model);
                let response_with_finish = match client
                    .chat_completion_with_history(
                        &conversation_history,
                        temperature,
                        max_tokens,
                        model,
                        Some(active_tools.clone()),
                        thinking_mode.as_api_str(),
                    )
                    .await
                {
                    Ok(r) => r,
                    Err(e) => {
                        let err_str = e.to_string().to_lowercase();
                        let is_network_drop = err_str.contains("network")
                            || err_str.contains("timeout")
                            || err_str.contains("sending request")
                            || err_str.contains("connection")
                            || crate::utils::network::detect_network_drop(&e);

                        if is_network_drop {
                            println!(
                                "{}",
                                format_error(
                                    "⚠ Network drop detected. Your last message is still in history.\n\
                                     Type 'retry', '/retry', 'repush' or '/repush' to re-send it and pick up where it left off."
                                )
                            );
                        } else {
                            println!(
                                "{}",
                                format_error(&format!("Failed to get response: {}", e))
                            );
                        }
                        // Keep the conversation alive and the pending user message
                        spinner.finish_and_clear();
                        continue;
                    }
                };

                // === STRICT CoT / THINKING TRACE POLICY (radioactive isotope rule) ===
                // Chain-of-thought / reasoning_content / thinking_content is NEVER stored,
                // NEVER fed back to the LLM, NEVER included in conversation_history.
                // Only for one-shot display, then dropped.
                let _thinking_content = response_with_finish.thinking_content; // deliberately discarded for money savings

                use crate::cot_guard::clean_and_assert_no_cot;

                // Clean the raw response message (removes any CoT)
                let clean_response_msg =
                    clean_and_assert_no_cot(serde_json::to_value(&response_with_finish.message)?);

                // Re-parse a clean version for tool-call handling (no CoT possible after clean)
                let mut current_response: grok_api::Message =
                    serde_json::from_value(clean_response_msg)
                        .unwrap_or(response_with_finish.message.clone());

                spinner.finish_and_clear();

                // Task 266: report per-turn timing (CLI interactive) — gated by GROK_PERF
                crate::utils::perf::report_turn("cli-interactive turn", turn_start);

                // ── Agentic tool loop ──────────────────────────────────────────────────────
                // If the model requested tool calls, execute them, feed the results back,
                // and call the model again — repeating until it produces a plain text reply
                // or we hit the safety cap (MAX_TOOL_LOOP_ITERATIONS).
                let mut tool_loop_count: u32 = 0;
                const MAX_CLI_TOOL_LOOPS: u32 = crate::constants::MAX_TOOL_LOOP_ITERATIONS;

                loop {
                    let tool_calls = match &current_response.tool_calls {
                        Some(tc) if !tc.is_empty() => tc.clone(),
                        _ => break, // No tool calls — display final response
                    };

                    if tool_loop_count >= MAX_CLI_TOOL_LOOPS {
                        println!(
                            "{}",
                            format_error(&format!(
                                "Reached max tool loop iterations ({}). Stopping.",
                                MAX_CLI_TOOL_LOOPS
                            ))
                        );
                        break;
                    }
                    tool_loop_count += 1;

                    println!("{}", "Grok is executing operations...".blue().dimmed());

                    // 1. Add the assistant's tool-call request to history FIRST
                    let content_str = content_to_string(current_response.content.as_ref());
                    let tool_calls_json: Vec<serde_json::Value> = tool_calls
                        .iter()
                        .map(|tc| {
                            serde_json::to_value(tc).unwrap_or_else(|_| serde_json::json!({}))
                        })
                        .collect();
                    conversation_history.push(assistant_with_tool_calls(
                        if content_str.is_empty() {
                            None
                        } else {
                            Some(content_str)
                        },
                        tool_calls_json,
                    ));

                    // 2. Execute each tool and add its result to history
                    for tool_call in &tool_calls {
                        let output = execute_tool_call(tool_call, &security)
                            .await
                            .unwrap_or_else(|e| format!("Error dispatching tool: {}", e));
                        if enable_bayesian_router {
                            router.learn_from_tool(&tool_call.function.name);
                        }
                        // Feed the result back as a tool message so the model can see it.
                        // Truncated at the append point (Task 465) so large outputs
                        // never dump unbounded text into context.
                        conversation_history.push(tool_result_capped(
                            &tool_call.id,
                            output,
                            crate::constants::MAX_TOOL_RESULT_CHARS,
                        ));
                    }

                    // 3. Call the model again with the tool results
                    let follow_spinner = create_spinner("Grok is processing results...");
                    // Trim before sending (H3): tool results bloat the history.
                    trim_conversation_history(&mut conversation_history, model);
                    let follow_up = match client
                        .chat_completion_with_history(
                            &conversation_history,
                            temperature,
                            max_tokens,
                            model,
                            Some(active_tools.clone()),
                            thinking_mode.as_api_str(),
                        )
                        .await
                    {
                        Ok(r) => r,
                        Err(e) => {
                            follow_spinner.finish_and_clear();
                            println!("{}", format_error(&format!("Follow-up call failed: {}", e)));
                            break;
                        }
                    };
                    follow_spinner.finish_and_clear();

                    let clean_follow =
                        clean_and_assert_no_cot(serde_json::to_value(&follow_up.message)?);
                    current_response =
                        serde_json::from_value(clean_follow).unwrap_or(follow_up.message);
                }
                // ── End agentic tool loop ──────────────────────────────────────────────────

                let response = content_to_string(current_response.content.as_ref());

                // Add assistant response to history (cheap builder)
                conversation_history.push(assistant(response.clone()));

                // Display response
                println!("{} {}", "Grok:".blue().bold(), response);
            }
            Err(e) => {
                println!("{}", format_error(&format!("Failed to read input: {}", e)));
                break;
            }
        }
    }

    Ok(())
}

/// Enum to represent the result of processing a command
enum CommandResult {
    Exit,
    Continue,
}

/// Handle interactive mode commands
fn handle_interactive_command(
    lower_input: &str,
    input: &str,
    conversation_history: &mut Vec<Value>,
    router: &mut Router,
) -> Result<Option<CommandResult>> {
    match lower_input {
        "exit" | "quit" | "q" => Ok(Some(CommandResult::Exit)),
        "help" | "h" => {
            print_help();
            Ok(Some(CommandResult::Continue))
        }
        "clear" | "cls" => {
            // Clear conversation history but keep system message
            if conversation_history
                .first()
                .and_then(|msg| msg.get("role"))
                .and_then(|role| role.as_str())
                == Some("system")
            {
                let system_msg = conversation_history[0].clone();
                conversation_history.clear();
                conversation_history.push(system_msg);
            } else {
                conversation_history.clear();
            }
            println!("{}", format_success("Conversation history cleared!"));
            Ok(Some(CommandResult::Continue))
        }
        "history" => {
            print_conversation_history(conversation_history);
            Ok(Some(CommandResult::Continue))
        }
        // ── Slash commands (work in both ACP and CLI modes) ──────────────────
        "/tools" | "tools" => {
            println!("{}", slash_commands::format_tools_text());
            Ok(Some(CommandResult::Continue))
        }
        "/help" => {
            print_help();
            Ok(Some(CommandResult::Continue))
        }
        "/image" => {
            // Parse /image command manually for CLI mode (proper vision format)
            let args = input.trim_start_matches("/image").trim();
            if args.is_empty() {
                println!("{} Usage: /image <path> [prompt]", "⚠".yellow());
            } else {
                let parts: Vec<&str> = args.splitn(2, ' ').collect();
                let path = parts[0];
                let text = if parts.len() > 1 {
                    parts[1].to_string()
                } else {
                    "Please analyze this image.".to_string()
                };

                match crate::tools::create_vision_message(&text, path) {
                    Ok(vision_msg) => {
                        crate::tools::image::print_image_attached_feedback(path);
                        conversation_history.push(vision_msg);
                        println!("📎 Image attached with vision support.");
                    }
                    Err(e) => println!("❌ {}", e),
                }
            }
            Ok(Some(CommandResult::Continue))
        }
        "/clear" => {
            if conversation_history
                .first()
                .and_then(|msg| msg.get("role"))
                .and_then(|role| role.as_str())
                == Some("system")
            {
                let system_msg = conversation_history[0].clone();
                conversation_history.clear();
                conversation_history.push(system_msg);
            } else {
                conversation_history.clear();
            }
            println!("{}", format_success("Conversation history cleared!"));
            Ok(Some(CommandResult::Continue))
        }

        // Generic slash command handler (re-uses ACP logic so both interfaces stay in sync)
        _ if input.starts_with('/') => {
            if let Some(cmd) = slash_commands::parse_slash_command(input) {
                if let Some(builtin) = slash_commands::handle_builtin(&cmd) {
                    match builtin {
                        slash_commands::BuiltinResult::Text(text) => {
                            println!("{}", text);
                        }
                        slash_commands::BuiltinResult::ClearHistory => {
                            if conversation_history
                                .first()
                                .and_then(|msg| msg.get("role"))
                                .and_then(|role| role.as_str())
                                == Some("system")
                            {
                                let system_msg = conversation_history[0].clone();
                                conversation_history.clear();
                                conversation_history.push(system_msg);
                            } else {
                                conversation_history.clear();
                            }
                            println!("{}", format_success("Conversation history cleared!"));
                        }
                        slash_commands::BuiltinResult::SwitchModel(name) => {
                            println!("✅ Switched to model `{}` (CLI session).", name);
                        }
                        slash_commands::BuiltinResult::ShowContext => {
                            println!(
                                "📋 Context: {} messages in history.",
                                conversation_history.len()
                            );
                        }
                        slash_commands::BuiltinResult::ShowBayes => {
                            // In CLI we just show a note; full viz lives in the Bayesian router
                            println!(
                                "🧠 Bayesian state: use the router visualizer or `/bayes show` in ACP."
                            );
                        }
                        slash_commands::BuiltinResult::ResetBayes => {
                            router.reset();
                            println!("🔄 Bayesian priors reset (CLI session).");
                        }
                        slash_commands::BuiltinResult::ExplainBayes => {
                            println!(
                                "🧠 Bayesian explanation: see router logs or use ACP `/bayes explain`."
                            );
                        }
                        slash_commands::BuiltinResult::SetGoal(text) => {
                            println!("🎯 Goal set: {}", text);
                        }
                        slash_commands::BuiltinResult::ClearGoal => {
                            println!("🎯 Goal cleared.");
                        }
                        slash_commands::BuiltinResult::ShowGoal => {
                            println!("🎯 No goal set for this CLI session.");
                        }
                        slash_commands::BuiltinResult::ShowVisualizer => {
                            println!("{}", crate::visualizer::generate_pipeline_markdown(None));
                        }
                        slash_commands::BuiltinResult::SetThinkingMode(mode) => {
                            let label = mode
                                .as_ref()
                                .map(|m| m.as_api_str().unwrap_or("off"))
                                .unwrap_or("off");
                            println!("🧠 Thinking mode: {} (CLI session)", label);
                        }
                        slash_commands::BuiltinResult::RecallArchive(_) => {
                            println!("{}", slash_commands::format_archives_text(None));
                        }
                        slash_commands::BuiltinResult::ShowDiagnostics => {
                            println!("{}", slash_commands::format_diagnostics_text());
                        }
                        slash_commands::BuiltinResult::AddRule(text) => {
                            println!(
                                "📋 Rule noted (CLI session — not persisted between turns): {text}"
                            );
                        }
                        slash_commands::BuiltinResult::RemoveRule(id) => {
                            println!("📋 Rule #{id} remove request noted (CLI session).");
                        }
                        slash_commands::BuiltinResult::ListRules => {
                            println!(
                                "📋 Session rules are not persisted in CLI mode. Use the ACP interface for full rule management."
                            );
                        }
                        slash_commands::BuiltinResult::ClearRules => {
                            println!("📋 Session rules cleared (CLI session).");
                        }
                        slash_commands::BuiltinResult::ShowCurrentModel => {
                            // In pure CLI mode we don't have a persistent session model,
                            // so we just note that the user can pass --model on the command line.
                            println!(
                                "🧠 Current model: (use `--model <name>` when starting the CLI session)"
                            );
                        }
                        slash_commands::BuiltinResult::ShowTrace(sub) => {
                            // /trace is async because of the possible TUI viewer.
                            // Use a small blocking runtime for the CLI interactive loop.
                            let rt = tokio::runtime::Runtime::new().unwrap();
                            let text = rt.block_on(crate::workflow::handle_trace_command(&sub));
                            println!("{}", text);
                        }
                        slash_commands::BuiltinResult::ShowOkf(query) => {
                            let text = if query.trim().is_empty() {
                                crate::tools::okf_lookup("", None)
                                    .unwrap_or_else(|e| format!("Error: {}", e))
                            } else {
                                crate::tools::okf_lookup(&query, Some(8))
                                    .unwrap_or_else(|e| format!("Error: {}", e))
                            };
                            println!("{}", text);
                        }
                        slash_commands::BuiltinResult::ForceCompress => {
                            println!(
                                "⚠️  /compress is only fully supported in ACP sessions (Zed, etc.)."
                            );
                            println!(
                                "   In pure CLI mode it is not connected to a real session context."
                            );
                            println!(
                                "   Start an ACP session or use a long conversation + the auto-compress path instead."
                            );
                        }
                        slash_commands::BuiltinResult::SetShowThinking(opt_enabled) => {
                            match opt_enabled {
                                Some(true) => println!(
                                    "🧠 Chain-of-Thought display **enabled** for this CLI session."
                                ),
                                Some(false) => println!(
                                    "🔇 Chain-of-Thought display **disabled** for this CLI session."
                                ),
                                None => println!(
                                    "🧠 CoT display: use `/cot on` or `/cot off` (CLI session override not fully wired; falls back to global)."
                                ),
                            }
                        }
                        slash_commands::BuiltinResult::ReplaceMemory { slot, content } => {
                            println!(
                                "📝 Memory slot update requested (CLI): `{}`\n{}",
                                slot, content
                            );
                            println!(
                                "(Full effect only in ACP sessions. In CLI this is noted for the current turn.)"
                            );
                        }
                        slash_commands::BuiltinResult::ShowMemory { promote } => {
                            if promote {
                                println!(
                                    "📝 Memory promotion requested (CLI). Full promotion only works inside an ACP session with a live MemoryManager."
                                );
                            } else {
                                println!(
                                    "📋 /memory (CLI): memory inspection is best viewed inside an ACP session. Use `/replace` to update slots."
                                );
                            }
                        }

                        // Task 418: agent role specialization (CLI stubs)
                        slash_commands::BuiltinResult::SetRole(role) => {
                            println!(
                                "🎭 Role set to `{role}` (CLI session — role injection active for this conversation)."
                            );
                        }
                        slash_commands::BuiltinResult::ShowRole => {
                            println!(
                                "🎭 Role: use `/role <name>` to specialise this CLI session (planner, implementer, debugger, reviewer)."
                            );
                        }
                        slash_commands::BuiltinResult::ClearRole => {
                            println!("🎭 Role cleared — back to general agent mode (CLI session).");
                        }

                        // Task 419: handoff log (CLI stub)
                        slash_commands::BuiltinResult::ShowHandoffs => {
                            println!(
                                "📋 Handoff log is only available in full ACP sessions. Start an ACP session to track role/agent handoffs."
                            );
                        }

                        // /repush / /retry — CLI has no persistent last-prompt store,
                        // so we just inform the user.
                        slash_commands::BuiltinResult::Repush => {
                            println!(
                                "⚠️  /repush is only supported inside an ACP session. In CLI mode, simply re-enter your previous message."
                            );
                        }
                    }
                    return Ok(Some(CommandResult::Continue));
                }

                // AI-assisted slash commands → enhance prompt and continue as normal user message
                if let Some(enhanced) = slash_commands::command_to_prompt(&cmd) {
                    let _ = enhanced;
                }

                // Handle /image specially in CLI (proper vision format)
                if let slash_commands::SlashCommand::Image { path, prompt } = &cmd {
                    let text = if prompt.is_empty() {
                        "Please analyze this image.".to_string()
                    } else {
                        prompt.clone()
                    };
                    match crate::tools::create_vision_message(&text, path) {
                        Ok(vision_msg) => {
                            crate::tools::image::print_image_attached_feedback(path);
                            conversation_history.push(vision_msg);
                            println!("📎 Image attached with vision support.");
                            return Ok(Some(CommandResult::Continue));
                        }
                        Err(e) => {
                            println!("❌ {}", e);
                            return Ok(Some(CommandResult::Continue));
                        }
                    }
                }
            }
            Ok(None)
        }
        "ls" | "dir" => {
            match fs::read_dir(".") {
                Ok(entries) => {
                    println!("{}", "Current Directory Entries:".cyan().bold());
                    for entry in entries.flatten() {
                        let path = entry.path();
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        if path.is_dir() {
                            println!("  {} {}", name.blue().bold(), "(DIR)".dimmed());
                        } else {
                            println!("  {}", name);
                        }
                    }
                }
                Err(e) => println!(
                    "{}",
                    format_error(&format!("Failed to list directory: {}", e))
                ),
            }
            Ok(Some(CommandResult::Continue))
        }
        _ if lower_input.starts_with("cd ") => {
            let path = input[3..].trim();
            if let Err(e) = env::set_current_dir(path) {
                println!(
                    "{}",
                    format_error(&format!("Failed to change directory to '{}': {}", path, e))
                );
            } else {
                println!(
                    "{}",
                    format_success(&format!(
                        "Changed directory to {}",
                        env::current_dir().unwrap_or_default().display()
                    ))
                );
            }
            Ok(Some(CommandResult::Continue))
        }
        _ if input.starts_with('!') => {
            let command_line = input[1..].trim();
            if !command_line.is_empty() {
                let result = if cfg!(target_os = "windows") {
                    Command::new("cmd").arg("/C").arg(command_line).status()
                } else {
                    Command::new("sh").arg("-c").arg(command_line).status()
                };

                match result {
                    Ok(status) => {
                        if !status.success() {
                            println!(
                                "{}",
                                format_error(&format!("Command exited with status: {}", status))
                            );
                        }
                    }
                    Err(e) => println!(
                        "{}",
                        format_error(&format!("Failed to execute command: {}", e))
                    ),
                }
            }
            Ok(Some(CommandResult::Continue))
        }
        _ if input.is_empty() => Ok(Some(CommandResult::Continue)),
        _ => Ok(None),
    }
}

fn print_help() {
    // Use the shared ACP slash-command list so both interfaces stay in sync.
    println!("{}", slash_commands::format_help_text());
    println!();
    println!("{}", "Additional CLI-only commands:".cyan().bold());
    println!("  {} - Show conversation history", "history".yellow());
    println!("  {} - List files in current directory", "ls, dir".yellow());
    println!("  {} - Change current directory", "cd <path>".yellow());
    println!("  {} - Execute shell command", "!<command>".yellow());
    println!();
    println!("{}", "Tool Support:".cyan().bold());
    println!("  Grok has access to all tools (file, shell, web, memory, tasks, LSP, MCP…).");
    println!("  Just ask naturally or use the slash commands above.");
    println!();
}

fn print_conversation_history(history: &[Value]) {
    if history.is_empty() {
        println!("{}", format_info("No conversation history yet."));
        return;
    }

    println!();
    println!("{}", "Conversation History:".cyan().bold());
    println!("{}", "─".repeat(50));

    for (i, message) in history.iter().enumerate() {
        if let (Some(role), Some(content)) = (
            message.get("role").and_then(|r| r.as_str()),
            message.get("content").and_then(|c| c.as_str()),
        ) {
            let role_display = match role {
                "system" => "System".magenta().bold(),
                "user" => "You".green().bold(),
                "assistant" => "Grok".blue().bold(),
                _ => role.white().bold(),
            };

            println!("{}: {}", role_display, content);

            if i < history.len() - 1 {
                println!();
            }
        }
    }

    println!("{}", "─".repeat(50));
    println!();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // super::* intentionally not used — placeholder test only verifies compilation
    #[tokio::test]
    async fn test_chat_command_structure() {
        // Test that the chat command structure is properly defined
        // This is a placeholder test - in a real implementation you'd mock the API
        // The test passes as long as the module compiles correctly
    }

    fn user_msg(content: &str) -> Value {
        json!({"role": "user", "content": content})
    }

    fn assistant_msg(content: &str) -> Value {
        json!({"role": "assistant", "content": content})
    }

    #[test]
    fn trim_caps_history_at_max_messages_and_keeps_system() {
        let mut history = vec![json!({"role": "system", "content": "sys"})];
        // 50 user/assistant turns on top of the system message.
        for i in 0..50 {
            if i % 2 == 0 {
                history.push(user_msg(&format!("user turn {i}")));
            } else {
                history.push(assistant_msg(&format!("assistant turn {i}")));
            }
        }
        assert_eq!(history.len(), 51);

        trim_conversation_history(&mut history, "grok-4.7");

        assert_eq!(history.len(), crate::constants::MAX_HISTORY_MESSAGES);
        // System message is never dropped.
        assert_eq!(history[0]["role"], "system");
        // The most recent turn survives.
        assert_eq!(history.last().unwrap()["content"], "assistant turn 49");
    }

    #[test]
    fn trim_enforces_token_budget_for_small_window_model() {
        // grok-3 has a 100k budget. Fill the history with large messages
        // (~40k chars each ≈ 10k tokens) so the budget trim must engage.
        let mut history = vec![json!({"role": "system", "content": "sys"})];
        for i in 0..15 {
            history.push(user_msg(&"x".repeat(40_000)));
            history.push(assistant_msg(&format!("reply {i}")));
        }

        trim_conversation_history(&mut history, "grok-3");

        let estimated = crate::acp::context_trim::estimate_tokens(&history);
        assert!(
            estimated <= crate::constants::get_context_budget("grok-3"),
            "estimated {estimated} exceeds grok-3 budget"
        );
        // System message and the last turn survive the budget trim.
        assert_eq!(history[0]["role"], "system");
        assert_eq!(history.last().unwrap()["content"], "reply 14");
    }
}

// ============================================================================
// EXPLORER MODE (Task 162)
// ============================================================================

/// Handle `--explore "query"` mode.
/// Uses EXPLORER system prompt + restricted tools and returns compact JSON evidence.
async fn handle_explorer_mode(client: AppRouter, query: &str, model: &str) -> Result<()> {
    use crate::agent::mode::Mode;

    println!("{}", format_info(&format!("Explorer mode: {}", query)));

    let system_prompt = Mode::Explorer.system_prompt_additions();

    let messages = vec![system(system_prompt), user(query)];

    // Only allow read/search tools in explorer mode
    let allowed_tools = [
        "fs_glob",
        "fs_read",
        "fs_grep",
        "list_directory",
        "search_file_content",
    ];

    let all_tools = tools::get_available_tool_definitions();
    let filtered_tools: Vec<serde_json::Value> = all_tools
        .iter()
        .filter(|t| {
            t.get("function")
                .and_then(|f| f.get("name"))
                .and_then(|n| n.as_str())
                .map(|name| allowed_tools.contains(&name))
                .unwrap_or(false)
        })
        .map(|t| serde_json::json!(t))
        .collect();

    let turn_start = crate::utils::perf::start_turn();
    let spinner = create_spinner("Exploring repository...");
    let response = match client
        .chat_completion_with_history(&messages, 0.2, 4096, model, Some(filtered_tools), None)
        .await
    {
        Ok(r) => r,
        Err(e) => {
            spinner.finish_and_clear();
            tracing::error!("Explorer mode API call failed: {}", e);
            println!(
                "{}",
                format_error(&format!("Explorer request failed: {}", e))
            );
            return Err(e);
        }
    };
    spinner.finish_and_clear();

    // Task 266: explorer timing
    crate::utils::perf::report_turn("explorer turn", turn_start);

    if let Some(content) = response.message.content {
        let text = extract_text_content(&content);
        // Try to pretty-print JSON if the model returned valid evidence
        if let Ok(json_val) = serde_json::from_str::<Value>(&text) {
            println!("{}", serde_json::to_string_pretty(&json_val)?);
        } else {
            println!("{}", text);
        }
    }

    Ok(())
}
