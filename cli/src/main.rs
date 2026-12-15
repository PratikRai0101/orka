//! thencee: pull and share project context from the command line.

mod api;
mod apply;
mod approvals;
mod args;
mod commands;
mod config;
mod credentials;
mod daemon_service;
mod desktop;
mod download_cache;
mod error;
mod exclude;
mod files;
mod git;
mod hook_context;
mod hooks;
mod layout;
mod memory;
mod paths;
mod pin;
mod resources;
mod snapshot;
mod sources;
#[cfg(test)]
mod testing;

use args::Command;
use commands::Output;
use error::Error;
use serde_json::{json, Value};
use std::io::Write;

fn main() {
    let words: Vec<_> = std::env::args_os().skip(1).collect();
    let json = words.iter().any(|word| word == "--json");
    if let Err(error) = paths::refuse_test_home() {
        std::process::exit(fail(error, json));
    }
    if words.first().is_some_and(|word| word == hooks::RUN_FLAG) {
        hooks::run(&words[1..]);
        return;
    }
    let code = match args::parse(words).and_then(|args| {
        // A newer thencee that npm started updates the pinned copy first.
        // `install` and `uninstall` change it themselves.
        if !matches!(args.command, Command::Install { .. } | Command::Uninstall) {
            pin::refresh_from_npm();
        }
        run(args.command, args.json)
    }) {
        Ok(output) => print(output, json),
        Err(error) => fail(error, json),
    };
    std::process::exit(code);
}

fn run(command: Command, json: bool) -> error::Result<Output> {
    match command {
        Command::Help(topic) => Ok(Output::new(
            args::help(topic.as_deref()),
            json!({"usage":args::help(topic.as_deref())}),
        )),
        Command::Version => Ok(Output::new(
            format!("thencee {}\n", pin::version()),
            json!({"version":pin::version()}),
        )),
        Command::Login {
            ticket,
            server,
            label,
            replace,
        } => commands::login(ticket, server, label, replace),
        Command::Logout => commands::logout(),
        Command::Status => commands::status(),
        Command::Install { force } => commands::install(force),
        Command::Uninstall => commands::uninstall(),
        Command::OnlyMe(action) => commands::only_me(action, json),
        Command::Link { project } => commands::link(project),
        Command::Pull => commands::pull(json),
        Command::Sync {
            project,
            server,
            account,
            full,
            engine,
            publish,
            wait,
        } => commands::sync(
            commands::SyncOptions {
                project,
                server,
                account,
                full,
                engine,
                publish,
                wait,
            },
            json,
        ),
        Command::Approve { skill, project } => commands::approve(&skill, project.as_deref(), json),
        Command::Daemon(action) => commands::daemon(action),
        Command::Hook { install, provider } => commands::hook(install, provider),
        Command::Share { path, project } => commands::share(path, project),
        Command::Join { link } => commands::join(link),
        Command::Open {
            target,
            project,
            out,
            native,
        } => commands::open(target, project, out, native),
    }
}

fn print(output: Output, json: bool) -> i32 {
    let mut stdout = std::io::stdout().lock();
    let written = if json {
        let mut value = output.json;
        if let Value::Object(fields) = &mut value {
            fields.insert("ok".into(), json!(output.error.is_none()));
            if let Some(error) = &output.error {
                fields.insert("error".into(), described(error));
            }
        }
        writeln!(stdout, "{}", escaped(&value.to_string()))
    } else {
        write!(stdout, "{}", printable(&output.text))
    };
    // A closed pipe (`thencee status | head`) isn't worth a panic.
    let _ = written.and_then(|()| stdout.flush());
    output.error.map_or(0, |error| error.kind.exit_code())
}

/// A failure as `--json` gives it.
fn described(error: &Error) -> Value {
    json!({"code":error.kind.code(),"message":error.message})
}

fn fail(error: Error, json: bool) -> i32 {
    // As in `print`, a closed pipe isn't worth a panic.
    let _ = if json {
        writeln!(
            std::io::stdout().lock(),
            "{}",
            escaped(&json!({"ok":false,"error":described(&error)}).to_string())
        )
    } else {
        writeln!(
            std::io::stderr().lock(),
            "thencee: {}",
            printable(&error.message)
        )
    };
    error.kind.exit_code()
}

/// JSON text with DEL, the C1 controls, `hidden` characters and variation
/// selectors escaped as well, so no terminal reads one as a control sequence
/// and nothing reorders, hides or restyles the text around it. They occur
/// only inside strings, where the escape stands for the same character; past
/// U+FFFF it is a UTF-16 pair.
fn escaped(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        let selector = matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}');
        if ('\u{7f}'..='\u{9f}').contains(&c) || hidden(c) || selector {
            for unit in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Characters that change how the text around them shows without showing
/// themselves: bidirectional controls, invisible format characters, fillers
/// that look like nothing and line separators. Joiners and variation
/// selectors, which some scripts and emoji need, stay.
fn hidden(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{180e}'
            | '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{3164}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

/// Text without terminal control. Messages carry the service's words and
/// teammates' titles, so escape sequences, control characters other than
/// newlines and tabs, and `hidden` characters are dropped: nothing can move
/// the cursor, recolour the terminal, reorder a line or rewrite what thencee
/// printed. Titles and names are kept on one line before they get here.
fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        // A control sequence: CSI up to its final byte, or a string such as
        // OSC up to BEL or ST. Any other escape takes one more character.
        let csi = match c {
            '\n' | '\t' => {
                out.push(c);
                continue;
            }
            '\u{1b}' => match chars.next() {
                Some('[') => true,
                Some(']' | 'P' | 'X' | '^' | '_') => false,
                Some('\n') => {
                    out.push('\n');
                    continue;
                }
                _ => continue,
            },
            '\u{9b}' => true,
            '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}' => false,
            c if c.is_control() || hidden(c) => continue,
            c => {
                out.push(c);
                continue;
            }
        };
        // The sequence's body goes too. A line break always ends it.
        while let Some(c) = chars.next() {
            if c == '\n' {
                out.push(c);
                break;
            }
            if csi && ('\u{40}'..='\u{7e}').contains(&c) {
                break;
            }
            if !csi && matches!(c, '\u{7}' | '\u{9c}') {
                break;
            }
            if !csi && c == '\u{1b}' {
                chars.next_if_eq(&'\\');
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{escaped, printable};

    #[test]
    fn hidden_characters_are_dropped_and_json_escapes_them() {
        assert_eq!(
            printable("Team\u{202e}gnp.exe\u{2066}\u{200b} line\u{2028}two"),
            "Teamgnp.exe linetwo"
        );
        assert_eq!(printable("family 👩\u{200d}💻"), "family 👩\u{200d}💻");
        let json = serde_json::json!({"name":"a\u{7f}b\u{9b}2Jc\u{a0}d"}).to_string();
        assert_eq!(escaped(&json), "{\"name\":\"a\\u007fb\\u009b2Jc\u{a0}d\"}");
        // Bidirectional and invisible format characters are escaped too, as
        // UTF-16 pairs past U+FFFF, and joiners stay.
        let name = "a\u{202a}\u{202e}b\u{2066}\u{2069}c\u{200e}\u{200f}d\u{61c}e\u{2028}\u{2029}f\u{e0041}g\u{200d}";
        let json = serde_json::json!({ "name": name }).to_string();
        let out = escaped(&json);
        assert_eq!(
            out,
            "{\"name\":\"a\\u202a\\u202eb\\u2066\\u2069c\\u200e\\u200fd\\u061ce\\u2028\\u2029f\\udb40\\udc41g\u{200d}\"}"
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&out).unwrap()["name"],
            name
        );
        // So are the soft hyphen, the grapheme joiner, fillers and musical
        // format controls. Variation selectors, which emoji need, stay in
        // text and are escaped in JSON.
        let name = "a\u{ad}b\u{34f}c\u{115f}\u{1160}d\u{3164}e\u{ffa0}f\u{1d173}\u{1d17a}g\u{2764}\u{fe0f}h\u{e0100}";
        assert_eq!(printable(name), "abcdefg\u{2764}\u{fe0f}h\u{e0100}");
        let json = serde_json::json!({ "name": name }).to_string();
        let out = escaped(&json);
        assert_eq!(
            out,
            "{\"name\":\"a\\u00adb\\u034fc\\u115f\\u1160d\\u3164e\\uffa0f\\ud834\\udd73\\ud834\\udd7ag\u{2764}\\ufe0fh\\udb40\\udd00\"}"
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&out).unwrap()["name"],
            name
        );
    }

    #[test]
    fn terminal_control_is_dropped() {
        assert_eq!(printable("plain\ttext\n"), "plain\ttext\n");
        assert_eq!(printable("\u{1b}[31mred\u{1b}[0m\r"), "red");
        assert_eq!(printable("\u{1b}[2J\u{1b}[1;1HDenied"), "Denied");
        // A hyperlink and a window title, ended by BEL and by ST.
        assert_eq!(
            printable("\u{1b}]8;;https://x.test\u{7}link\u{1b}]8;;\u{1b}\\ \u{1b}]0;title\u{7}"),
            "link "
        );
        assert_eq!(printable("\u{9b}2Jgone\u{0}\u{7f}"), "gone");
        // An unended string stops at the line's end.
        assert_eq!(printable("a\u{1b}]0;never ended\nnext"), "a\nnext");
        assert_eq!(printable("\u{1b}c\u{1b}"), "");
    }
}
