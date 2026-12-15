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
    // Codex inserts a mentioned skill's SKILL.md as a message of its own.
    let whole = text.trim();
    if whole.starts_with("<skill>\n<name>") && whole.ends_with("</skill>") {
        return None;
    }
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
    let messages = conversation_messages(records);
    if messages.is_empty() {
        return "No readable conversation messages. View the full transcript for setup and tool records."
            .into();
    }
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
}
