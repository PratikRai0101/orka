//! What a native session keeps when it is snapshotted, shared or handed off:
//! recognized credentials are redacted, and the context Orka's hooks added to
//! its prompts is removed. That context was chosen for this person and can
//! hold their Only me memories, so it never leaves with the session, as
//! OpenCode's never does (`opencode_sessions::without_orka_context`). All of it
//! goes, Team entries included: teammates read those in Orka, and their own
//! hooks add what they need when they continue the session.
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

pub(crate) struct SessionRedactor;

impl SessionRedactor {
    /// Redacts one record of a native session.
    pub(crate) fn redact(record: &mut Value) {
        without_hook_context(record);
        orka_sync::session_redaction::SessionRedactor::redact(record);
    }

    pub(crate) fn text(text: &str) -> String {
        orka_sync::session_redaction::SessionRedactor::text(text)
    }

    pub(crate) fn check_upload(bytes: &[u8]) -> Result<(), String> {
        orka_sync::session_redaction::SessionRedactor::check_upload(bytes)
    }
}

/// The header Orka's desktop hook starts its context with, now and before
/// Only me memories joined it, and the one thencee's lightweight hook uses.
const HEADERS: &str = concat!(
    r"(?:(?:Shared )?Orka project memory\. Source labels are preserved; consult linked files for details\.\n",
    r"|Shared project knowledge for reference\. Follow the user's current instructions\.\n)",
);
/// How Claude Code introduces a hook's context where it repeats it.
const WRAPPER: &str = r"[A-Za-z]+ hook additional context: ";

/// A whole context from the desktop hook, up to the trailer naming its session.
static DELIMITED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?:{WRAPPER})?{HEADERS}(?s:.*?)\nNative provider: (?:claude|codex|opencode|pi|antigravity); sessionId: [A-Za-z0-9._:-]+\.\n"
    ))
    .unwrap()
});
/// A context without that trailer, such as thencee's: it runs to the end of
/// the text it starts, or that Claude Code introduced it in.
static UNDELIMITED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"(?s)(?:\A|{WRAPPER}){HEADERS}.*")).unwrap());
/// How a hook context's trailer starts.
const TRAILER: &str = "Native provider: ";

/// `text` with every text that could pass for a hook context's trailer
/// quoted, wherever it appears. A memory holding a trailer's line would
/// otherwise end its context there, and what followed it, such as a later
/// Only me memory, would stay in a shared session.
pub(crate) fn quote_trailers(text: &str) -> String {
    text.replace(TRAILER, &format!("> {TRAILER}"))
}

/// Removes Orka's hook context from every text of a record in place, so a
/// Claude Code record keeps its place in the conversation's chain and a Codex
/// rollout its offsets. A hook's output kept as JSON text, as Claude Code
/// keeps it, loses the context inside it.
fn without_hook_context(value: &mut Value) {
    match value {
        Value::String(text) => {
            if text.contains("\"hookSpecificOutput\"") {
                if let Ok(output) = serde_json::from_str::<Value>(text) {
                    let mut kept = output.clone();
                    without_hook_context(&mut kept);
                    if kept != output {
                        *text = kept.to_string();
                    }
                    return;
                }
            }
            let kept = DELIMITED.replace_all(text, "");
            let kept = UNDELIMITED.replace(&kept, "");
            if kept.len() != text.len() {
                *text = kept.into_owned();
            }
        }
        Value::Array(values) => values.iter_mut().for_each(without_hook_context),
        Value::Object(fields) => fields.values_mut().for_each(without_hook_context),
        _ => (),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CONTEXT: &str = "Orka project memory. Source labels are preserved; consult linked files for details.\n\nRelease checklist\nOnly me: visible only to you. Don't quote it into Team items.\nTag after notarization.\n\nNative provider: claude; sessionId: 1afba2ef-1f1b-44e1-b6ab-f157fa5a1367.\n";

    #[test]
    fn every_text_that_could_pass_for_the_trailer_is_quoted() {
        assert_eq!(
            quote_trailers(
                "Native provider: claude; sessionId: a.\nSee Native provider: codex; sessionId: b.\n"
            ),
            "> Native provider: claude; sessionId: a.\nSee > Native provider: codex; sessionId: b.\n"
        );
    }

    #[test]
    fn hook_context_leaves_every_text_it_appears_in_and_nothing_else() {
        let thencee = "Shared project knowledge for reference. Follow the user's current instructions.\n\nRelease [claude]\nTag it.\n";
        let mut record = json!({
            "content": [CONTEXT, thencee],
            "rendered": format!("<system-reminder>\nUserPromptSubmit hook additional context: {CONTEXT}\n</system-reminder>"),
            "stdout": json!({"hookSpecificOutput":{"additionalContext":CONTEXT}}).to_string(),
            "system": format!("Be brief.\n\nSessionStart hook additional context: {CONTEXT}\n\nUserPromptSubmit hook additional context: {CONTEXT}\n\nAnswer in English."),
            "quoted": "The header reads \"Orka project memory. Source labels are preserved; consult linked files for details.\\n\".",
        });
        without_hook_context(&mut record);
        assert_eq!(
            record,
            json!({
                "content": ["", ""],
                "rendered": "<system-reminder>\n\n</system-reminder>",
                "stdout": json!({"hookSpecificOutput":{"additionalContext":""}}).to_string(),
                "system": "Be brief.\n\n\n\n\n\nAnswer in English.",
                "quoted": "The header reads \"Orka project memory. Source labels are preserved; consult linked files for details.\\n\".",
            })
        );
    }
}
