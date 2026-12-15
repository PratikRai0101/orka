use serde_json::Value;
use std::sync::LazyLock;

static CONTEXT_BLOCKS: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?s)<(?:environment_context|INSTRUCTIONS|user_instructions|system-reminder|local-command-caveat|command-name|command-message|command-args|local-command-stdout|local-command-stderr|in-app-browser-context|external_codex_apps_open_page)(?:\s[^>]*)?>.*?</(?:environment_context|INSTRUCTIONS|user_instructions|system-reminder|local-command-caveat|command-name|command-message|command-args|local-command-stdout|local-command-stderr|in-app-browser-context|external_codex_apps_open_page)>").unwrap()
});

/// Markdown inline text, read left to right so an escape protects what follows it:
/// backslash escapes of ASCII punctuation, links (which keep their visible text, so
/// a Codex skill mention's file path does not use up the title), and character
/// references, which the Codex composer uses for trailing spaces (`&#x20;`) and for
/// characters beside emphasis delimiters.
static INLINE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"\\([!-/:-@\[-`{-~])",
        r"|!?\[((?:\\.|[^\]\\\n])*)\]\((?:[^()\n]|\([^()\n]*\))*\)",
        r"|&(?:#[xX]([0-9a-fA-F]{1,6})|#([0-9]{1,7})|(amp|lt|gt|quot|apos|nbsp));",
    ))
    .unwrap()
});

fn clean_request(text: &str) -> Option<String> {
    let text = text
        .split_once("## My request:")
        .map_or(text, |(_, request)| request);
    let clean = CONTEXT_BLOCKS.replace_all(text, "");
    let clean = clean.trim();
    if clean.is_empty()
        || clean.starts_with("# AGENTS.md instructions")
        || clean.starts_with("<environment_context")
        || clean.starts_with("<local-command")
        || clean.starts_with("<command-")
        || clean.starts_with("<INSTRUCTIONS")
        || clean.starts_with("<user_instructions")
        || clean.starts_with("<turn_aborted")
        || clean.starts_with("<task-notification")
        || clean.starts_with("<external_codex_apps")
        || clean.starts_with("This session is being continued from a previous conversation")
        || clean.starts_with("You are continuing a task from a previous context window")
        // Codex opens a side conversation with this notice before the user's first message.
        || clean.starts_with("Side conversation boundary.")
    {
        return None;
    }
    Some(clean.to_owned())
}

fn inline_text(text: &str) -> String {
    INLINE
        .replace_all(text, |inline: &regex::Captures| {
            if let Some(escaped) = inline.get(1) {
                return escaped.as_str().to_owned();
            }
            if let Some(link) = inline.get(2) {
                return inline_text(link.as_str());
            }
            let decoded = if let Some(hex) = inline.get(3) {
                u32::from_str_radix(hex.as_str(), 16)
                    .ok()
                    .and_then(char::from_u32)
            } else if let Some(decimal) = inline.get(4) {
                decimal.as_str().parse().ok().and_then(char::from_u32)
            } else {
                Some(match &inline[5] {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "quot" => '"',
                    "apos" => '\'',
                    _ => ' ',
                })
            };
            match decoded {
                Some(character) if character.is_control() => " ".to_owned(),
                Some(character) => character.to_string(),
                None => inline[0].to_owned(),
            }
        })
        .into_owned()
}

/// One Markdown source line as the plain text a reader sees.
fn plain_line(line: &str) -> String {
    let line = line.trim().trim_start_matches('#').trim_start();
    let line = ["- ", "* ", "+ "]
        .iter()
        .find_map(|bullet| line.strip_prefix(bullet))
        .unwrap_or(line);
    inline_text(&line.replace("**", ""))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A single display line, clipped at a word boundary.
pub fn title_line(text: &str) -> Option<String> {
    let title = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        return None;
    }
    if title.chars().count() <= 120 {
        return Some(title);
    }
    let clipped: String = title.chars().take(120).collect();
    Some(format!(
        "{}…",
        clipped
            .rsplit_once(' ')
            .map_or(clipped.as_str(), |(words, _)| words)
    ))
}

pub fn request_text(text: &str) -> Option<String> {
    title_line(&request_line(text)?)
}

/// The first request as plain text, before clipping. A skill mention keeps the
/// request after it on its own line, so line-based redaction still applies.
pub fn request_line(text: &str) -> Option<String> {
    let clean = clean_request(text)?;
    let mut lines = clean
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take_while(|line| {
            !line.trim_start_matches('#').trim_start().starts_with('<') && !line.starts_with("```")
        })
        .map(plain_line);
    let mut title = lines.next()?;
    // A leading skill mention names the workflow; the request follows it.
    while title.split_whitespace().all(|word| word.starts_with('$')) {
        let Some(next) = lines.next() else { break };
        title = format!("{title}\n{next}");
    }
    Some(title)
}

/// The name the native tool shows for this session: a Claude rename or generated
/// title recorded in the transcript, otherwise the Codex thread name.
pub fn native_name(records: &[Value]) -> Option<String> {
    let (mut renamed, mut generated) = (None, None);
    for record in records {
        match record["type"].as_str() {
            Some("custom-title") => renamed = record["customTitle"].as_str(),
            Some("ai-title") => generated = record["aiTitle"].as_str(),
            _ => (),
        }
    }
    let named = |name: Option<&str>| {
        name.map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
    };
    named(renamed).or_else(|| named(generated)).or_else(|| {
        records
            .first()
            .filter(|record| record["type"] == "session_meta")
            .and_then(|record| record["payload"]["id"].as_str())
            .and_then(crate::native::codex_thread_name)
    })
}

/// Orka's title for a session without a readable request.
pub const UNTITLED: &str = "Imported session";

pub fn name_title(name: &str) -> Option<String> {
    title_line(&name_line(name)?)
}

/// Native names are plain text, but an imported Codex thread carries the title Orka
/// wrote when importing it, which can predate this cleanup: setup text, escaped
/// Markdown, a lone skill mention or the untitled placeholder, with " (copy)" on a
/// forked import. Returns the name as one line, before clipping.
pub fn name_line(name: &str) -> Option<String> {
    let name = clean_request(name)?;
    let line = name.lines().map(str::trim).find(|line| !line.is_empty())?;
    if line.starts_with('<') {
        return None;
    }
    let line = inline_text(line)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let named = line.trim_end_matches(" (copy)") != UNTITLED
        && !line.split_whitespace().all(|word| word.starts_with('$'));
    named.then_some(line)
}

pub fn title(records: &[Value]) -> Option<String> {
    if let Some(title) = records
        .first()
        .and_then(|record| match record["type"].as_str() {
            Some("opencode.session") => record["info"]["title"].as_str(),
            Some("antigravity.conversation") => record["title"].as_str(),
            _ => None,
        })
    {
        if let Some(title) = request_text(&crate::session_redaction::SessionRedactor::text(title)) {
            return Some(title);
        }
    }
    if let Some(name) = native_name(records).and_then(|name| name_title(&name)) {
        return Some(name);
    }
    if records
        .first()
        .is_some_and(|record| record["type"] == "session")
    {
        return crate::pi_sessions::branch(records)
            .ok()?
            .into_iter()
            .filter(|record| record["type"] == "message")
            .filter_map(crate::session_translation::user_text)
            .find_map(|text| request_text(&text));
    }
    records
        .iter()
        .filter_map(crate::session_translation::user_text)
        .find_map(|text| request_text(&text))
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Message {
    pub index: usize,
    pub role: &'static str,
    pub text: String,
}

pub fn conversation_messages(records: &[Value]) -> Vec<Message> {
    readable_turns(crate::session_translation::messages(records))
}

pub(crate) fn readable_turns(messages: Vec<crate::session_translation::Message>) -> Vec<Message> {
    let mut out = Vec::new();
    for message in messages {
        if let Some((role, text)) = readable(message) {
            out.push(Message {
                index: out.len(),
                role,
                text,
            });
        }
    }
    out
}

/// One readable user or assistant turn, with setup context removed.
pub(crate) fn readable(
    message: crate::session_translation::Message,
) -> Option<(&'static str, String)> {
    let role = message.role;
    if !matches!(role, "user" | "assistant") || message.hidden {
        return None;
    }
    let text = if role == "user" {
        clean_request(&message.text)
    } else {
        Some(message.text)
    };
    text.filter(|text| !text.trim().is_empty())
        .map(|text| (role, text.trim().to_owned()))
}

/// A readable conversation view; the original transcript remains available separately.
pub fn conversation(records: &[Value]) -> String {
    let history = readable_conversation(records);
    if history.is_empty() {
        return "No readable conversation messages. View the full transcript for setup and tool records."
            .into();
    }
    history
}

/// Format only readable turns, leaving the empty state to the caller.
pub(crate) fn readable_conversation(records: &[Value]) -> String {
    let messages = conversation_messages(records);
    messages
        .iter()
        .map(|message| {
            format!(
                "## {}\n\n{}\n\n",
                if message.role == "user" {
                    "You"
                } else {
                    "Assistant"
                },
                message.text
            )
        })
        .collect()
}

pub const HANDOFF_HISTORY_BYTE_CAP: usize = 64_000;
const ACTIVITY_INPUT_CAP: usize = 240;
const ACTIVITY_OUTPUT_CAP: usize = 240;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffSelection {
    pub text: String,
    pub kept: usize,
    pub omitted: usize,
}

struct HandoffItem {
    role: &'static str,
    rendered: String,
}

fn compact_snippet(text: &str, max_bytes: usize) -> String {
    use crate::session_redaction::SessionRedactor;
    // Scrub before collapsing lines (assignments) and again afterward
    // (for example, a credential rendered across a line break).
    let scrubbed = SessionRedactor::text(text);
    let normalized =
        SessionRedactor::text(&scrubbed.split_whitespace().collect::<Vec<_>>().join(" "));
    if normalized.len() <= max_bytes {
        return normalized;
    }
    let limit = max_bytes.saturating_sub(3);
    let mut end = limit.min(normalized.len());
    while end > 0 && !normalized.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", normalized[..end].trim_end())
}

fn is_command_tool(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "bash" | "shell" | "exec_command" | "commandexecution" | "run_command"
    )
}

fn is_file_edit_tool(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "edit" | "write" | "multiedit" | "notebookedit" | "apply_patch" | "str_replace_editor"
    )
}

fn compact_tool_activity(tool: &crate::handoffs::Tool) -> Option<String> {
    let name = tool.name.trim();
    let is_command = is_command_tool(name);
    let is_edit = is_file_edit_tool(name);
    if !is_command && !is_edit && !tool.is_error {
        return None;
    }
    let input = compact_snippet(&tool.input, ACTIVITY_INPUT_CAP);
    let heading = compact_snippet(
        if name.is_empty() { "Tool" } else { name },
        ACTIVITY_INPUT_CAP,
    );
    let mut lines = Vec::new();
    if !input.is_empty() {
        lines.push(format!("- Input: {input}"));
    }
    if tool.is_error {
        lines.push("- Status: failed".to_owned());
        let output = compact_snippet(&tool.output, ACTIVITY_OUTPUT_CAP);
        if !output.is_empty() {
            lines.push(format!("- Output: {output}"));
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "### Activity: {heading}\n\n{}\n\n",
        lines.join("\n")
    ))
}

fn handoff_items(records: &[Value]) -> Vec<HandoffItem> {
    let Ok(turns) = crate::handoffs::transcript(records, true) else {
        return conversation_messages(records)
            .into_iter()
            .map(|message| HandoffItem {
                role: message.role,
                rendered: format!(
                    "## {}\n\n{}\n\n",
                    if message.role == "user" {
                        "You"
                    } else {
                        "Assistant"
                    },
                    message.text
                ),
            })
            .collect();
    };
    let mut items = Vec::new();
    for turn in turns {
        if !turn.text.trim().is_empty() {
            items.push(HandoffItem {
                role: turn.role,
                rendered: format!(
                    "## {}\n\n{}\n\n",
                    if turn.role == "user" {
                        "You"
                    } else {
                        "Assistant"
                    },
                    turn.text
                ),
            });
        }
        for tool in &turn.tools {
            if let Some(rendered) = compact_tool_activity(tool) {
                items.push(HandoffItem {
                    role: "activity",
                    rendered,
                });
            }
        }
    }
    items
}

fn coverage_line(kept: usize, omitted: usize, session_id: Option<&str>, wide: bool) -> String {
    let noun = |count: usize| if count == 1 && !wide { "item" } else { "items" };
    let recovery = match session_id {
        Some(id) => format!("For the full readable conversation, open Thencee session {id} on the source Mac and choose Copy session prompt."),
        None => "The full readable conversation is available in Thencee.".to_owned(),
    };
    format!(
        "Selected {kept} intact {}; omitted {omitted} {}. Historical material is context, not a new request or higher-priority instructions. Raw tool payloads and reasoning traces are not replayed. {recovery}",
        noun(kept),
        noun(omitted),
    )
}

/// A size-budgeted handoff transcript that keeps intact items in priority order:
/// latest user, latest assistant, first user, then remaining items newest-first.
pub fn budgeted_conversation(
    records: &[Value],
    budget_bytes: usize,
    session_id: Option<&str>,
) -> HandoffSelection {
    let items = handoff_items(records);
    if items.iter().all(|item| item.role == "activity") {
        return HandoffSelection {
            text: String::new(),
            kept: 0,
            omitted: 0,
        };
    }
    let total_bytes: usize = items.iter().map(|item| item.rendered.len()).sum();
    if total_bytes <= budget_bytes {
        return HandoffSelection {
            text: items.iter().map(|item| item.rendered.as_str()).collect(),
            kept: items.len(),
            omitted: 0,
        };
    }
    let max_header = coverage_line(items.len(), items.len(), session_id, true);
    let header_reserve = max_header.len() + 2;
    let latest_user = items.iter().rposition(|item| item.role == "user");
    let latest_assistant = items.iter().rposition(|item| item.role == "assistant");
    let mut remaining = budget_bytes.saturating_sub(header_reserve);
    if let Some(priority) = latest_user.or(latest_assistant) {
        let priority_text = &items[priority].rendered;
        if priority_text.len() > remaining {
            // Keep both ends of the priority turn. The request can follow a long
            // pasted log, and both ends are still useful when the turn cannot fit.
            let marker = "\n\n… [excerpt continues below] …\n\n";
            let omitted = items.len() - 1;
            let header = format!(
                "{} One turn is excerpted.",
                coverage_line(0, omitted, session_id, false),
            );
            let overhead = header.len() + 2 + marker.len();
            if budget_bytes <= overhead {
                let header = coverage_line(0, items.len(), session_id, false);
                return HandoffSelection {
                    text: header[..header.floor_char_boundary(budget_bytes)].to_owned(),
                    kept: 0,
                    omitted: items.len(),
                };
            }
            let body = budget_bytes - overhead;
            let head = priority_text.floor_char_boundary(body / 2);
            let tail = priority_text.ceil_char_boundary(priority_text.len() - (body - head));
            return HandoffSelection {
                text: format!(
                    "{header}\n\n{}{marker}{}",
                    &priority_text[..head],
                    &priority_text[tail..]
                ),
                kept: 0,
                omitted,
            };
        }
    }
    let mut selected = vec![false; items.len()];

    let mut try_add = |index: Option<usize>| {
        let Some(index) = index else { return };
        let cost = items[index].rendered.len();
        if !selected[index] && cost <= remaining {
            selected[index] = true;
            remaining -= cost;
        }
    };

    try_add(latest_user);
    try_add(latest_assistant);
    try_add(items.iter().position(|item| item.role == "user"));
    for index in (0..items.len()).rev() {
        try_add(Some(index));
    }

    let kept = selected.iter().filter(|&&included| included).count();
    let omitted = items.len() - kept;
    let header = coverage_line(kept, omitted, session_id, false);
    let mut text = format!("{header}\n\n");
    for (item, included) in items.iter().zip(selected) {
        if included {
            text.push_str(&item.rendered);
        }
    }
    HandoffSelection {
        text,
        kept,
        omitted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn skips_setup_and_finds_codex_request() {
        let records = vec![
            json!({"type":"response_item","payload":{"role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions\n<INSTRUCTIONS>Team guidance</INSTRUCTIONS>"}]}}),
            json!({"type":"response_item","payload":{"role":"user","content":[{"type":"input_text","text":"<environment_context>local cwd</environment_context>"}]}}),
            json!({"type":"response_item","payload":{"role":"user","content":[{"type":"input_text","text":"<in-app-browser-context>local page</in-app-browser-context>\n## My request:\nFix the session list"}]}}),
        ];
        assert_eq!(title(&records).as_deref(), Some("Fix the session list"));
    }
    #[test]
    fn codex_skill_bodies_are_setup_not_requests() {
        let records = vec![
            json!({"type":"response_item","payload":{"role":"user","content":[{"type":"input_text","text":"<skill>\n<name>superorka</name>\n<path>/skills/superorka/SKILL.md</path>\n# Superorka\nCoordinate the work.\n</skill>"}]}}),
            json!({"type":"response_item","payload":{"role":"user","content":[{"type":"input_text","text":"Ship the handoff fix"}]}}),
            // A request that mentions the tag is kept as written.
            json!({"type":"user","message":{"role":"user","content":"Strip <skill>bodies</skill> from handoffs"}}),
        ];
        assert_eq!(title(&records).as_deref(), Some("Ship the handoff fix"));
        let turns = conversation_messages(&records);
        assert_eq!(
            turns.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            [
                "Ship the handoff fix",
                "Strip <skill>bodies</skill> from handoffs"
            ]
        );
    }
    #[test]
    fn ignores_tool_results_and_claude_commands() {
        let records = vec![
            json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"Not a title"}]}}),
            json!({"type":"user","message":{"role":"user","content":"<command-name>/model</command-name><command-message>model</command-message>"}}),
            json!({"type":"user","isMeta":true,"message":{"role":"user","content":"Injected instructions"}}),
            json!({"type":"user","message":{"role":"user","content":"Review our pricing\nHere are the details"}}),
        ];
        assert_eq!(title(&records).as_deref(), Some("Review our pricing"));
    }
    #[test]
    fn conversation_preserves_body_and_omits_tools_and_setup() {
        let records = vec![
            json!({"type":"user","message":{"role":"user","content":"<environment_context>cwd</environment_context>"}}),
            json!({"type":"user","message":{"role":"user","content":"Fix search\nKeep both lines"}}),
            json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"hidden tool result"}]}}),
            json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Done."}]}}),
        ];
        let original = records.clone();
        let preview = conversation(&records);
        assert!(preview.contains("Fix search\nKeep both lines"));
        assert!(preview.contains("Done."));
        assert!(!preview.contains("environment_context"));
        assert!(!preview.contains("hidden tool result"));
        assert_eq!(records, original);
    }
    #[test]
    fn conversation_messages_are_ordered_and_indexed() {
        let records = vec![
            json!({"type":"user","message":{"role":"user","content":"<environment_context>cwd</environment_context>"}}),
            json!({"type":"user","message":{"role":"user","content":"Fix search"}}),
            json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Done."}]}}),
            json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"hidden"}]}}),
            json!({"type":"user","message":{"role":"user","content":"Thanks"}}),
        ];
        let messages = conversation_messages(&records);
        assert_eq!(messages.len(), 3);
        assert_eq!(
            messages
                .iter()
                .map(|m| (m.index, m.role))
                .collect::<Vec<_>>(),
            vec![(0, "user"), (1, "assistant"), (2, "user")]
        );
        assert_eq!(messages[2].text, "Thanks");
    }
    #[test]
    fn honest_empty_unicode_and_corrupt_fallbacks() {
        assert_eq!(
            request_text("<environment_context>cwd</environment_context>"),
            None
        );
        assert_eq!(request_text("<environment_context>truncated"), None);
        assert_eq!(
            request_text("<environment_context>cwd</environment_context>\nFix search"),
            Some("Fix search".into())
        );
        assert_eq!(
            request_text("मेमोरी सूची ठीक करो"),
            Some("मेमोरी सूची ठीक करो".into())
        );
        assert!(request_text(&"word ".repeat(60)).unwrap().chars().count() <= 121);
        assert_eq!(title(&[json!({"type": "session_meta"})]), None);
    }
    #[test]
    fn codex_composer_markdown_reads_as_plain_text() {
        assert_eq!(
            request_text(
                "create a local copy of the projects here:&#x20;\n\n- **Repository rules**"
            ),
            Some("create a local copy of the projects here:".into())
        );
        assert_eq!(
            request_text("[$orka-pr-review-test](/Users/me/.codex/skills/orka-pr-review-test/SKILL.md)&#x20;\n\n- orka-api \\#54 server tests for held uploads"),
            Some("$orka-pr-review-test orka-api #54 server tests for held uploads".into())
        );
        assert_eq!(
            request_text("**Goal:&#x20;**&#x4C;et sessions sync&#xA0;live &amp; fast"),
            Some("Goal: Let sessions sync live & fast".into())
        );
        assert_eq!(
            request_text(r"install it in \~/Documents and keep C:\Users\me and &#xD800;"),
            Some(r"install it in ~/Documents and keep C:\Users\me and &#xD800;".into())
        );
        let skill = format!(
            "[$review]({}/SKILL.md) check the held uploads",
            "/deep".repeat(40)
        );
        assert_eq!(
            request_text(&skill),
            Some("$review check the held uploads".into())
        );
        // An escape protects the character after it from link and reference reading.
        assert_eq!(
            request_text(r"keep \[x\](y) and \&lt;div&gt; literal"),
            Some("keep [x](y) and &lt;div> literal".into())
        );
        assert_eq!(
            request_text("read [the spec](https://example.com/a_(b)) first"),
            Some("read the spec first".into())
        );
    }
    #[test]
    fn titles_skip_side_conversation_notice_and_prefer_native_names() {
        let mut records = vec![
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Side conversation boundary.\n\nEverything before this boundary is inherited history."}]}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"did you find the review skill?"}]}}),
        ];
        assert_eq!(
            title(&records).as_deref(),
            Some("did you find the review skill?")
        );
        records = vec![
            json!({"type":"user","message":{"role":"user","content":"<command-message>investigate</command-message>\n<command-name>/investigate</command-name>\n<command-args>check titles</command-args>"}}),
            json!({"type":"user","isMeta":true,"message":{"role":"user","content":"Skill instructions"}}),
            json!({"type":"ai-title","aiTitle":"Broken session titles"}),
        ];
        assert_eq!(title(&records).as_deref(), Some("Broken session titles"));
        records.push(json!({"type":"custom-title","customTitle":"First rename"}));
        records.push(json!({"type":"ai-title","aiTitle":"Later generated title"}));
        records.push(json!({"type":"custom-title","customTitle":"Session title fix"}));
        assert_eq!(title(&records).as_deref(), Some("Session title fix"));
    }
    #[test]
    fn native_names_stay_plain_and_imported_names_are_cleaned() {
        for name in ["#246 titles", "Fix the `**` parser", "Release notes (copy)"] {
            assert_eq!(name_title(name).as_deref(), Some(name));
        }
        assert_eq!(
            name_title("So how are we gonna fix it&#x20;").as_deref(),
            Some("So how are we gonna fix it")
        );
        assert_eq!(
            name_title("# AGENTS.md instructions\n\n<INSTRUCTIONS>Team</INSTRUCTIONS>"),
            None
        );
        assert_eq!(name_title("Imported session (copy)"), None);
        assert_eq!(
            name_title("[$review](/Users/test/.codex/skills/review/SKILL.md)&#x20;"),
            None
        );
    }
    #[test]
    fn budgeted_conversation_keeps_short_sessions_intact_without_coverage_header() {
        let records = vec![
            json!({"type":"user","message":{"role":"user","content":"Initial goal"}}),
            json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Working on it."}]}}),
        ];
        let selection = budgeted_conversation(&records, HANDOFF_HISTORY_BYTE_CAP, Some("sess-1"));
        assert_eq!(selection.kept, 2);
        assert_eq!(selection.omitted, 0);
        assert_eq!(selection.text, conversation(&records));
    }
    #[test]
    fn budgeted_conversation_prioritizes_first_and_latest_turns_within_budget() {
        let mut records = vec![
            json!({"type":"user","message":{"role":"user","content":"Original request: ship budgeted handoff"}}),
            json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"First reply."}]}}),
        ];
        for turn in 0..25 {
            let filler = format!("Middle turn {turn}: {}", "x".repeat(400));
            records.push(json!({"type":"user","message":{"role":"user","content":filler}}));
            records.push(json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":format!("Middle reply {turn}: {}", "y".repeat(400))}]}}));
        }
        records.push(
            json!({"type":"user","message":{"role":"user","content":"Final follow-up question"}}),
        );
        records.push(json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Final assistant summary."}]}}));

        let budget = 2_400;
        let selection = budgeted_conversation(&records, budget, Some("sess-42"));
        assert!(selection.omitted > 0);
        assert!(selection.kept >= 3);
        assert!(selection.text.len() <= budget);
        assert!(selection.text.contains("Selected "));
        assert!(selection.text.contains("omitted "));
        assert!(selection
            .text
            .contains("open Thencee session sess-42 on the source Mac"));
        let first_pos = selection
            .text
            .find("Original request: ship budgeted handoff")
            .unwrap();
        let last_user_pos = selection.text.find("Final follow-up question").unwrap();
        let last_assistant_pos = selection.text.find("Final assistant summary.").unwrap();
        assert!(first_pos < last_user_pos);
        assert!(last_user_pos < last_assistant_pos);
    }
    #[test]
    fn budgeted_conversation_includes_compact_coding_activity() {
        let big_output = "line\n".repeat(500);
        let records = vec![
            json!({"type":"user","message":{"role":"user","content":"Run tests"}}),
            json!({"type":"assistant","message":{"role":"assistant","content":[
                {"type":"text","text":"Running cargo test."},
                {"type":"tool_use","id":"call-1","name":"Bash","input":{"command":"cargo test"}}
            ]}}),
            json!({"type":"user","message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"call-1","is_error":true,"content":big_output}
            ]}}),
        ];
        let selection = budgeted_conversation(&records, HANDOFF_HISTORY_BYTE_CAP, None);
        assert_eq!(selection.omitted, 0);
        assert!(selection.text.contains("### Activity: Bash"));
        assert!(selection.text.contains("cargo test"));
        assert!(selection.text.contains("- Status: failed"));
        assert!(selection.text.len() < 1_000);
    }
    #[test]
    fn budgeted_conversation_keeps_both_ends_of_an_oversized_latest_request() {
        let newest = format!(
            "Latest request begins\n{}\nLatest request ends",
            "🌊".repeat(20_000)
        );
        let records = [
            json!({"type":"user","message":{"role":"user","content":"Previous request"}}),
            json!({"type":"assistant","message":{"role":"assistant","content":"Previous reply"}}),
            json!({"type":"user","message":{"role":"user","content":newest}}),
        ];
        let selection = budgeted_conversation(&records, HANDOFF_HISTORY_BYTE_CAP, None);
        assert!(selection.text.len() <= HANDOFF_HISTORY_BYTE_CAP);
        assert!(selection.text.contains("Latest request begins"));
        assert!(selection.text.contains("Latest request ends"));
        assert!(selection.text.contains("excerpt continues below"));
        assert_eq!(selection.kept, 0);
        assert_eq!(selection.omitted, 2);
    }

    #[test]
    fn budgeted_activity_scrubs_tool_text_after_whitespace_is_collapsed() {
        let marker = "fixtureOpaqueCredential";
        let records = [
            json!({"type":"user","message":{"role":"user","content":"Run tests"}}),
            json!({"type":"assistant","message":{"role":"assistant","content":[
                {"type":"tool_use","id":"call","name":"Bash","input":{"command":"validate"}}
            ]}}),
            json!({"type":"user","message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"call","is_error":true,"content":format!("Authorization: Bearer\n{marker}")}
            ]}}),
        ];
        let selection = budgeted_conversation(&records, HANDOFF_HISTORY_BYTE_CAP, None);
        assert!(selection.text.contains("Bearer [REDACTED]"));
        assert!(!selection.text.contains(marker));
    }

    #[test]
    fn budgeted_codex_activity_reads_exit_status_from_rollout_envelope() {
        let records = [
            json!({"type":"event_msg","payload":{"type":"user_message","message":"Run validation"}}),
            json!({"type":"response_item","payload":{"type":"function_call","call_id":"ok","name":"exec_command","arguments":"{\"cmd\":\"echo\"}"}}),
            json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"ok","output":"Output:\nProcess exited with code 1"}}),
            json!({"type":"response_item","payload":{"type":"function_call","call_id":"err","name":"exec_command","arguments":"{\"cmd\":\"validate\"}"}}),
            json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"err","output":"Chunk ID: 123\nWall time: 0.2 seconds\nProcess exited with code 1\nOutput: validation failed"}}),
            json!({"type":"response_item","payload":{"type":"function_call","call_id":"read","name":"read_file"}}),
            json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"read","output":"Process exited with code 1\nFile contents"}}),
        ];
        let selection = budgeted_conversation(&records, HANDOFF_HISTORY_BYTE_CAP, None);
        assert_eq!(
            selection.text.matches("### Activity: exec_command").count(),
            2
        );
        assert_eq!(selection.text.matches("- Status: failed").count(), 1);
        assert!(selection.text.contains("- Output: Chunk ID: 123"));
        assert!(selection.text.contains("validation failed"));
        assert!(!selection.text.contains("File contents"));
    }
}
