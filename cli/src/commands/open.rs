//! `thencee open`: a browser handoff link's prompt, or a team session as a
//! handoff, saved as Markdown for a new conversation with your assistant.
//! It writes only the handoff, and in a linked checkout the `.gitignore`
//! that hides it, so it runs where the Orka app is installed too.

use super::{connections_page, current_checkout, link_server, one_line, Output, Signed};
use crate::api::{self, Api};
use crate::config::{self, Link};
use crate::error::{Error, Result};
use crate::exclude::{self, OWN_IGNORE};
use crate::files;
use crate::git;
use crate::paths::display;
use reqwest::{Method, Url};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const UNKNOWN: &str = "Pass a handoff link, such as https://app.thencee.com/handoff/…, or a session ID from list_sessions.";

const NOT_OFFERED: &str = "This server doesn't offer opening sessions from thencee yet.";

const NO_SESSIONS: &str = "This thencee sign-in doesn't include sessions. Reconnect your assistant to Hosted MCP with sessions included, then ask it to sign in thencee again and run the command it gives you.";

/// What to open.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    /// A browser handoff's link: the Dashboard's origin and the link's token.
    Link { origin: String, token: String },
    /// A team session, by its ID.
    Session(String),
}

/// A handoff ready to save.
struct Handoff {
    /// Its file's name in `.thencee/handoffs/`: the server's, made safe, and
    /// marked with what it holds, since the server's name may not tell.
    filename: String,
    /// Whether that name says which handoff the file holds, as a session
    /// revision's does: then a file already there is this handoff, even
    /// edited. Otherwise only the same text is.
    named: bool,
    markdown: String,
    /// What to send with a session's handoff. A link's Markdown is the
    /// prompt itself.
    starter: Option<String>,
    /// The session's title, when the server gives it.
    title: Option<String>,
    /// What `--json` adds.
    details: Value,
}

pub fn open(
    target: String,
    project: Option<String>,
    out: Option<String>,
    native: Option<String>,
) -> Result<Output> {
    let target = parse(&target)?;
    let project = match project {
        Some(_) if matches!(target, Target::Link { .. }) => {
            return Err(Error::usage(
                "--project is for a session ID. A handoff link names its handoff itself.",
            ))
        }
        Some(project) => Some(
            id(&project).ok_or_else(|| Error::usage("--project needs a project ID (a UUID)."))?,
        ),
        None => None,
    };
    let linked = match current_checkout() {
        Ok(root) => config::link_for(&root)?.map(|link| (root, link)),
        Err(_) => None,
    };
    if let Some(provider) = native {
        if out.is_some() {
            return Err(Error::usage("Choose --out or --native for this copy."));
        }
        let Target::Session(session) = target else {
            return Err(Error::usage("--native needs a Team session ID."));
        };
        return super::native_open::open(
            &session,
            project.as_deref(),
            linked.as_ref().map(|(_, link)| link),
            &provider,
        );
    }
    let from_link = matches!(target, Target::Link { .. });
    let handoff = match target {
        Target::Link { origin, token } => download(&origin, &token)?,
        Target::Session(session) => {
            prepare(&session, project, linked.as_ref().map(|(_, link)| link))?
        }
    };
    let (saved, mut warnings) = match (out, &linked) {
        (Some(out), _) => {
            let path = save_to(&out, &handoff.markdown)?;
            (
                Some(Saved {
                    path,
                    before: false,
                }),
                Vec::new(),
            )
        }
        (None, Some((root, _))) => {
            let (saved, warning) = save_in(root, &handoff)?;
            (Some(saved), warning.into_iter().collect())
        }
        (None, None) => (None, Vec::new()),
    };
    // A link's handoff holds the link, which anyone can use until it expires.
    if let Some(Saved { path, .. }) = saved.as_ref().filter(|_| from_link) {
        if git::ignored(path) == Some(false) {
            warnings.push(format!(
                "Git doesn't ignore {}, and it holds the handoff's link, which anyone can use. Keep it out of commits.",
                display(path)
            ));
        }
    }
    Ok(output(handoff, saved, warnings))
}

/// A handoff link or a session ID. Links to a handoff's page and to its
/// downloads both work.
fn parse(input: &str) -> Result<Target> {
    let input = input.trim();
    if let Some(session) = id(input) {
        return Ok(Target::Session(session));
    }
    let unknown = || Error::usage(UNKNOWN);
    let url = Url::parse(input).map_err(|_| unknown())?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(unknown());
    }
    let segments: Option<Vec<&str>> = url.path_segments().map(Iterator::collect);
    let key = match segments.as_deref() {
        Some(["handoff", key] | ["handoff", key, "download"]) => *key,
        _ => return Err(unknown()),
    };
    // A project's handoff, by its ID, opens only with a Dashboard sign-in.
    if id(key).is_some() {
        return Err(Error::failed(
            "This handoff link needs a sign-in to the Orka Dashboard, so thencee can't open it. Open it in your browser.",
        ));
    }
    if key.len() != 64
        || !key
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(unknown());
    }
    let origin = link_server(&url).ok_or_else(unknown)?;
    Ok(Target::Link {
        origin,
        token: key.to_owned(),
    })
}

/// A session or project ID, lowercased: a UUID in its usual form.
fn id(text: &str) -> Option<String> {
    if text.len() != 36 {
        return None;
    }
    uuid::Uuid::try_parse(text).ok().map(|id| id.to_string())
}

/// A browser handoff's prompt, from the Dashboard that made the link. The
/// link's token is the access, so it needs no sign-in. The service hands
/// these out only through Orka Cloud's Dashboard.
fn download(origin: &str, token: &str) -> Result<Handoff> {
    // Any address can look like a handoff link, so say which one this is.
    let _ = writeln!(io::stderr(), "Getting the handoff from {origin}.");
    let reply =
        Api::new(origin, None)?.download(&format!("/handoff/{token}/download?format=md"))?;
    if reply.status != 200 {
        let said = api::server_text(&serde_json::from_slice(&reply.bytes).unwrap_or_default());
        return Err(Error::failed(if said.is_empty() {
            format!(
                "{origin} couldn't send the handoff (HTTP {}).",
                reply.status
            )
        } else {
            said
        }));
    }
    let markdown = reply
        .content_type
        .split(';')
        .next()
        .filter(|kind| kind.trim().eq_ignore_ascii_case("text/markdown"))
        .and_then(|_| String::from_utf8(reply.bytes).ok())
        .ok_or_else(|| {
            Error::failed(format!(
                "{origin} didn't answer with a handoff. Check the link."
            ))
        })?;
    Ok(Handoff {
        // Two links may get the same name, so the start of the token's hash,
        // which doesn't show the token, tells their files apart.
        filename: file_name(
            attachment(&reply.disposition).unwrap_or("handoff"),
            &files::digest(token.as_bytes())[..8],
        ),
        named: false,
        markdown,
        starter: None,
        title: None,
        details: json!({"from": "link", "origin": origin}),
    })
}

/// The file name in a `Content-Disposition: attachment` header's `filename`
/// parameter, among any others and in any case.
fn attachment(disposition: &str) -> Option<&str> {
    let mut parts = disposition.split(';');
    if !parts.next()?.trim().eq_ignore_ascii_case("attachment") {
        return None;
    }
    parts.find_map(|part| {
        let (name, value) = part.split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case("filename")
            .then(|| value.trim().trim_matches('"'))
    })
}

/// A team session's handoff, as Hosted MCP's `prepare_claude_handoff`
/// prepares it, but naming no assistant. `project` is `--project`, or else
/// the linked checkout's.
fn prepare(session: &str, project: Option<String>, link: Option<&Link>) -> Result<Handoff> {
    let signed = Signed::load(link.map(|link| link.server.as_str()))?;
    let project = match (project, link) {
        (Some(project), _) => project,
        (None, Some(link)) if link.server == signed.credential.server => link.project_id.clone(),
        (None, Some(_)) => {
            return Err(Error::failed(
                "This checkout was linked on another server. Run `thencee link` again, or pass --project <id>.",
            ))
        }
        (None, None) => {
            return Err(Error::failed(
                "Pass --project <id> with the session's project, or run this in a checkout linked with `thencee link`.",
            ))
        }
    };
    let reply = signed
        .api
        .send(
            Method::POST,
            "/v2/cli/handoff",
            Some(&json!({"projectId": project, "sessionId": session})),
        )
        .map_err(|(_, error)| error)?;
    if !(200..300).contains(&reply.status) {
        return Err(refusal(
            reply.status,
            &reply.body,
            &project,
            session,
            &signed.credential.server,
        ));
    }
    let body = reply.body;
    let (Some(filename), Some(markdown), Some(starter)) = (
        body["filename"].as_str(),
        body["markdown"].as_str(),
        body["starterPrompt"].as_str(),
    ) else {
        return Err(Error::failed("The server returned an invalid handoff."));
    };
    // The server names the file for the project, so the session and the
    // revision it holds tell one handoff from another. The whole ID, since
    // a file there with this name counts as this handoff.
    let revision = body["sources"][0]["revision"].as_u64();
    let mark = match revision {
        Some(revision) => format!("{session}-r{revision}"),
        None => session.to_owned(),
    };
    Ok(Handoff {
        filename: file_name(filename, &mark),
        // The server stamps each copy with when it prepared it, so only the
        // name can say that a file holds this revision.
        named: revision.is_some(),
        markdown: markdown.to_owned(),
        starter: Some(starter.to_owned()),
        title: body["sources"][0]["title"].as_str().map(str::to_owned),
        details: json!({
            "from": "session",
            "projectId": project,
            "sessionId": session,
            "sources": body["sources"],
        }),
    })
}

/// The session route's refusals in words. Services from before the route
/// refuse it as one thencee can't use, or don't know it.
pub(super) fn refusal(
    status: u16,
    body: &Value,
    project: &str,
    session: &str,
    server: &str,
) -> Error {
    let said = api::server_text(body);
    match (status, body["code"].as_str().unwrap_or_default()) {
        (403, "cli_route_unavailable") => Error::failed(NOT_OFFERED),
        (404, _) if said == "Source unavailable" => Error::failed(format!(
            "Session {session} isn't in project {project}, or this sign-in can't read it."
        )),
        (404, _) => Error::failed(NOT_OFFERED),
        (403, "not_granted") if said.contains("sessions") => Error::failed(NO_SESSIONS),
        (403, "not_granted") => Error::failed(format!(
            "This thencee sign-in doesn't include project {project}. Add the project to its assistant connection with Choose projects in {}. If the project isn't listed, ask its Owner to turn on assistant access.",
            connections_page(server)
        )),
        (403, "not_member") => Error::failed(format!(
            "This account isn't a member of project {project}."
        )),
        (403, "project_archived") => Error::failed(format!("Project {project} is archived.")),
        (403, "project_deleted") => Error::failed(format!("Project {project} was deleted.")),
        (400, _) if said == "Choose a session for sessionId" => Error::failed(format!(
            "{session} isn't a session. Pass a session ID from list_sessions."
        )),
        _ => api::failure(status, body),
    }
}

/// The most characters a handoff file's name has when its mark leaves room,
/// so a path under `.thencee\handoffs\` stays short enough for Windows
/// programs that stop at 260 characters.
const NAME_LIMIT: usize = 64;

/// A safe name for a handoff file from the server's `name` and the `mark`
/// that tells it apart: of the name, letters, digits, `.`, `_` and `-` only,
/// anything else as `-`, with no dot or dash at either end, so never hidden,
/// and cut to keep the whole name within `NAME_LIMIT`, since the mark is
/// what makes it unique; then `-<mark>.md`; and never a name Windows keeps
/// for a device.
fn file_name(name: &str, mark: &str) -> String {
    let stem = match name.len().checked_sub(3) {
        Some(end) if name.is_char_boundary(end) && name[end..].eq_ignore_ascii_case(".md") => {
            &name[..end]
        }
        _ => name,
    };
    let stem: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    // What's left is ASCII, so a character is a byte.
    let room = NAME_LIMIT.saturating_sub(format!("-{mark}.md").len());
    let stem: String = stem.trim_matches(['.', '-']).chars().take(room).collect();
    let stem = match stem.trim_end_matches(['.', '-']) {
        "" => "handoff",
        stem => stem,
    };
    let name = format!("{stem}-{mark}.md");
    if files::validate_windows_name(&name).is_err() {
        format!("handoff-{name}")
    } else {
        name
    }
}

/// Where a handoff went, and whether it was there before.
struct Saved {
    path: PathBuf,
    before: bool,
}

/// Saves a handoff in the linked checkout at `root`, in `.thencee/handoffs/`,
/// which `.thencee/.gitignore` hides from Git. It never replaces anything
/// there: a file that is already this handoff counts as saved. It says when
/// it couldn't write that `.gitignore`.
fn save_in(root: &Path, handoff: &Handoff) -> Result<(Saved, Option<String>)> {
    // When Git can't say what it tracks, nothing counts as tracked.
    let tracked = git::tracked(root, &BTreeSet::from([".thencee".to_owned()])).unwrap_or_default();
    let warning = exclude::hide_own(root, &tracked).err().map(|error| {
        format!(
            "Couldn't write {OWN_IGNORE}: {}. Git may show the handoff as a new file.",
            error.message
        )
    });
    let folder = root.join(".thencee").join("handoffs");
    files::safe_directory(root, &folder)?;
    let path = folder.join(&handoff.filename);
    let markdown = handoff.markdown.as_bytes();
    let before = !files::create(&path, markdown).map_err(|error| {
        Error::failed(format!(
            "{}. Pass --out <file> to save the handoff to a file you name.",
            error.message.trim_end_matches('.')
        ))
    })?;
    // A symlink there isn't followed, whatever it leads to.
    let same = || {
        fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file())
            && (handoff.named || fs::read(&path).is_ok_and(|bytes| bytes == markdown))
    };
    if before && !same() {
        return Err(Error::failed(format!(
            "{} already exists. Remove it, or pass --out <file> to save this handoff elsewhere.",
            display(&path)
        )));
    }
    Ok((Saved { path, before }, warning))
}

/// Saves a handoff where `--out` says, replacing a file that is there.
fn save_to(out: &str, markdown: &str) -> Result<PathBuf> {
    let path = std::env::current_dir()
        .map_err(|error| Error::failed(format!("Can't read the current folder: {error}")))?
        .join(out);
    if path.is_dir() {
        return Err(Error::failed(format!(
            "{} is a folder. Name a file with --out.",
            display(&path)
        )));
    }
    files::atomic(&path, markdown.as_bytes())?;
    Ok(path)
}

/// Where the handoff went, or the handoff itself, then what to send with
/// it, which prints last.
fn output(handoff: Handoff, saved: Option<Saved>, warnings: Vec<String>) -> Output {
    let mut json = handoff.details;
    json["path"] = json!(saved.as_ref().map(|saved| display(&saved.path)));
    json["alreadySaved"] = json!(saved.as_ref().is_some_and(|saved| saved.before));
    json["starterPrompt"] = json!(handoff.starter);
    json["warnings"] = json!(warnings);
    let mut text = String::new();
    match &saved {
        Some(Saved { path, before }) => {
            let path = display(path);
            text.push_str(&match (&handoff.title, before) {
                (_, true) => format!("Already saved: {path}\n"),
                (Some(title), false) => {
                    format!("Saved the handoff for \"{}\" to {path}.\n", one_line(title))
                }
                (None, false) => format!("Saved the handoff to {path}.\n"),
            });
            for warning in &warnings {
                text.push_str(&format!("{warning}\n"));
            }
        }
        None => {
            text.push_str(&handoff.markdown);
            if !text.ends_with('\n') {
                text.push('\n');
            }
            json["markdown"] = json!(handoff.markdown);
        }
    }
    match (&handoff.starter, &saved) {
        (Some(starter), Some(_)) => text.push_str(&format!(
            "Start a new conversation with your assistant in the project's checkout, attach that file and send:\n\n{starter}\n"
        )),
        (Some(starter), None) => text.push_str(&format!(
            "\n---\n\nStart a new conversation with your assistant, attach this handoff and send:\n\n{starter}\n"
        )),
        (None, Some(_)) => text.push_str(
            "Paste its text into a new conversation with your assistant, or attach the file, to continue.\n",
        ),
        (None, None) => {}
    }
    Output::new(text, json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Kind;

    const SESSION: &str = "0d6f3a2b-7c1e-4f5a-9b8c-1d2e3f4a5b6c";
    const TOKEN: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";

    #[test]
    fn targets_are_links_or_session_ids() {
        assert_eq!(parse(SESSION).unwrap(), Target::Session(SESSION.into()));
        assert_eq!(
            parse(&format!(" {} ", SESSION.to_uppercase())).unwrap(),
            Target::Session(SESSION.into())
        );
        let link = |origin: &str| Target::Link {
            origin: origin.into(),
            token: TOKEN.into(),
        };
        for address in [
            format!("https://dashboard.tryorka.ai/handoff/{TOKEN}"),
            format!("https://dashboard.tryorka.ai/handoff/{TOKEN}/download?format=zip"),
            format!("https://dashboard.tryorka.ai/handoff/{TOKEN}#prompt"),
        ] {
            assert_eq!(
                parse(&address).unwrap(),
                link("https://dashboard.tryorka.ai"),
                "{address}"
            );
        }
        assert_eq!(
            parse(&format!("http://127.0.0.1:3000/handoff/{TOKEN}")).unwrap(),
            link("http://127.0.0.1:3000")
        );
        assert_eq!(
            parse(&format!("https://dashboard.tryorka.ai./handoff/{TOKEN}")).unwrap(),
            link("https://dashboard.tryorka.ai")
        );
        for input in [
            String::new(),
            "list_sessions".into(),
            SESSION.replace('-', ""),
            format!("{{{SESSION}}}"),
            format!("https://dashboard.tryorka.ai/h/{TOKEN}"),
            format!(
                "https://dashboard.tryorka.ai/handoff/{}",
                TOKEN.to_uppercase()
            ),
            format!("https://dashboard.tryorka.ai/handoff/{}", &TOKEN[1..]),
            format!("https://dashboard.tryorka.ai/handoff/{TOKEN}/zip"),
            format!("http://dashboard.example.com/handoff/{TOKEN}"),
            format!("file:///handoff/{TOKEN}"),
            // A link with a user name or password isn't a Dashboard's.
            format!("https://user:secret@dashboard.tryorka.ai/handoff/{TOKEN}"),
            format!("https://user@dashboard.tryorka.ai/handoff/{TOKEN}"),
            format!("https://:secret@dashboard.tryorka.ai/handoff/{TOKEN}"),
        ] {
            let error = parse(&input).unwrap_err();
            assert_eq!(error.kind, Kind::Usage, "{input}");
        }
        let error = parse(&format!("https://dashboard.tryorka.ai/handoff/{SESSION}")).unwrap_err();
        assert_eq!(error.kind, Kind::Failed);
        assert!(error
            .message
            .contains("needs a sign-in to the Orka Dashboard"));
    }

    #[test]
    fn file_names_are_safe() {
        for (given, safe) in [
            ("orka-handoff-6f1c2b8e.md", "orka-handoff-6f1c2b8e-m.md"),
            ("fix-the-sync-bug.MD", "fix-the-sync-bug-m.md"),
            ("../../etc/passwd", "etc-passwd-m.md"),
            ("..\\..\\x.md", "x-m.md"),
            ("/abs/path.md", "abs-path-m.md"),
            ("C:\\Windows\\x.md", "C--Windows-x-m.md"),
            (".hidden.md", "hidden-m.md"),
            ("evil name\u{0}.md", "evil-name-m.md"),
            ("notes.txt", "notes.txt-m.md"),
            ("café", "caf-m.md"),
            ("", "handoff-m.md"),
            ("...", "handoff-m.md"),
            (".md", "handoff-m.md"),
            ("-.-", "handoff-m.md"),
            // The mark keeps most device names from being one.
            ("CON.md", "CON-m.md"),
            ("com1.tar.md", "handoff-com1.tar-m.md"),
            ("nul.x", "handoff-nul.x-m.md"),
        ] {
            assert_eq!(file_name(given, "m"), safe, "{given:?}");
        }
        // The server's name is cut so the whole name stays within 64
        // characters, since the mark is what tells one file from another.
        let mark = format!("{SESSION}-r3");
        assert_eq!(
            file_name(
                "orka-handoff-6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f.md",
                &mark
            ),
            format!("orka-handoff-6f1c2b8e-{mark}.md")
        );
        let long = file_name(&format!("{}.md", "a".repeat(300)), "m");
        assert_eq!(long, format!("{}-m.md", "a".repeat(59)));
        assert_eq!(long.len(), 64);
        // A cut that would end on a dot or dash drops it.
        let cut = file_name(&format!("{}-b", "a".repeat(58)), "m");
        assert_eq!(cut, format!("{}-m.md", "a".repeat(58)));
    }

    #[test]
    fn attachment_names_are_read() {
        assert_eq!(
            attachment("attachment; filename=\"fix-the-sync-bug.md\""),
            Some("fix-the-sync-bug.md")
        );
        assert_eq!(attachment("Attachment;filename=a.md"), Some("a.md"));
        // Parameters come in any case and order.
        assert_eq!(attachment("attachment; FILENAME=\"b.md\""), Some("b.md"));
        assert_eq!(
            attachment("attachment; size=12; filename=\"c.md\"; creation-date=\"x\""),
            Some("c.md")
        );
        // An encoded name alone leaves the default.
        assert_eq!(attachment("attachment; filename*=UTF-8''d.md"), None);
        assert_eq!(attachment("inline; filename=a.md"), None);
        assert_eq!(attachment("attachment"), None);
        assert_eq!(attachment(""), None);
    }

    #[test]
    fn session_refusals_are_mapped() {
        let project = "6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";
        let said = |status: u16, body: Value| {
            refusal(status, &body, project, SESSION, "https://orka.example.com").message
        };
        assert_eq!(
            said(
                403,
                json!({"code":"cli_route_unavailable","error":"thencee can't use this request."})
            ),
            NOT_OFFERED
        );
        assert_eq!(said(404, json!({"error":"Not found"})), NOT_OFFERED);
        assert_eq!(said(404, Value::Null), NOT_OFFERED);
        assert_eq!(
            said(404, json!({"error":"Source unavailable"})),
            format!("Session {SESSION} isn't in project {project}, or this sign-in can't read it.")
        );
        assert_eq!(
            said(
                403,
                json!({"code":"not_granted","error":"This thencee sign-in doesn't include sessions."})
            ),
            NO_SESSIONS
        );
        assert_eq!(
            said(403, json!({"code":"not_granted","error":"Project access denied"})),
            format!("This thencee sign-in doesn't include project {project}. Add the project to its assistant connection with Choose projects in your server's connections page. If the project isn't listed, ask its Owner to turn on assistant access.")
        );
        assert_eq!(
            said(
                403,
                json!({"code":"not_member","error":"Project access denied"})
            ),
            format!("This account isn't a member of project {project}.")
        );
        assert_eq!(
            said(
                403,
                json!({"code":"project_deleted","error":"Project access denied"})
            ),
            format!("Project {project} was deleted.")
        );
        assert_eq!(
            said(
                400,
                json!({"code":"","error":"Choose a session for sessionId"})
            ),
            format!("{SESSION} isn't a session. Pass a session ID from list_sessions.")
        );
        assert_eq!(
            said(
                409,
                json!({"error":"Session changed since expectedRevision."})
            ),
            "Session changed since expectedRevision. (HTTP 409)"
        );
        let expired = refusal(
            401,
            &Value::Null,
            project,
            SESSION,
            "https://orka.example.com",
        );
        assert_eq!(expired.kind, Kind::SignIn);
    }
}
