//! `thencee join`: previews a project invite, opens its join page in the
//! browser and says what comes next. thencee can't join on its own: the
//! service joins an account through its own sign-in, never a thencee
//! credential, so it never calls `/v2/join`.

use super::{
    connections_page, days_left, describe_date, link_server, linked_here, one_line, parse_time,
    Output, Signed,
};
use crate::api::{self, Api};
use crate::config::{self, Config, DEFAULT_SERVER};
use crate::credentials::{self, TOKEN_VARIABLE};
use crate::desktop::{self, APP};
use crate::error::{Error, Result};
use crate::paths;
use chrono::Utc;
use reqwest::{Method, Url};
use serde_json::json;
use std::{
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Orka Cloud's Dashboard, whose join links are for Orka Cloud's service.
const DASHBOARD_ORIGINS: [&str; 3] = [
    "https://app.thencee.com",
    "https://app.tryorka.ai",
    "https://dashboard.tryorka.ai",
];

/// The app's `parseProjectInvite` message, with "Pass" where the app's
/// text field says "Paste".
const INVALID: &str = "Pass a valid Thencee invite link or token.";

const LINK_STEP: &str = "In the project's Git checkout, run `thencee link --project <id>` with the project ID shown after you join.";

pub fn join(link: String) -> Result<Output> {
    let (token, named) = invite(&link)?;
    let config = config::load()?;
    let server = match &named {
        Some(server) => server.clone(),
        None => credentials::server_variable()?
            .or_else(|| {
                config
                    .session
                    .as_ref()
                    .map(|session| session.server.clone())
            })
            .unwrap_or_else(|| DEFAULT_SERVER.to_owned()),
    };
    let api = Api::new(&server, None)?;
    let project = preview(&api, &token, named.is_none())?;
    let page = Page::read(&api);
    let url = format!(
        "{}/join/{token}",
        match &page {
            Page::Dashboard { origin, .. } => origin,
            _ => &server,
        }
    );
    let opened = browse(&url);
    let signed_in = if credentials::token_variable_set() {
        token_accepted(&server)
    } else {
        signed_in_to(&config, &server)
    };
    let app = desktop::installed().is_some_and(|found| found.app);
    let next = next_steps(&page, opened, &server, signed_in, app);

    let mut text = match &project {
        Some(project) => format!("Invite to {} on {server}.\n", one_line(&project.name)),
        None => format!(
            "Invite on {server}. This server can't preview invites, so thencee can't name the project.\n"
        ),
    };
    if let Some(role) = project.as_ref().and_then(|project| project.role.as_deref()) {
        text.push_str(&match role {
            "contributor" => {
                "You join as a contributor: you can read what the team shares and publish to it.\n"
                    .to_owned()
            }
            "consumer" => "You join as a consumer: you can read what the team shares.\n".to_owned(),
            other => format!("You join as a {}.\n", one_line(other)),
        });
    }
    if let Some(expiry) = project
        .as_ref()
        .and_then(|project| expiry(&project.expires_at))
    {
        text.push_str(&format!("{expiry}\n"));
    }
    // thencee can't see what a program that took the page did with it, so
    // the link shows too. It holds the invite you already have.
    text.push_str(&if opened {
        format!("\nSent the join page to your browser. If you don't see it there, open this link in a browser:\n  {url}\n")
    } else {
        format!("\nOpen this link in a browser to join:\n  {url}\n")
    });
    text.push_str("\nNext:\n");
    for (number, step) in next.iter().enumerate() {
        text.push_str(&format!("  {}. {step}\n", number + 1));
    }
    Ok(Output::new(
        text,
        json!({
            "server": server,
            "project": project.map(|project| json!({
                "name": project.name,
                "knowledgeRole": project.role,
                "expiresAt": project.expires_at,
            })),
            "joinUrl": url,
            "opened": opened,
            "next": next,
        }),
    ))
}

/// An invite's token, and the server its link names. Accepts what the app's
/// `parseProjectInvite` accepts: a bare token, `orka://join/<token>` with at
/// most one `server`, and `https://<host>/join/<token>` on the service, and
/// also on Orka Cloud's Dashboard. Like the app's `URL`, it takes an empty
/// query or fragment for none.
fn invite(input: &str) -> Result<(String, Option<String>)> {
    let input = input.trim();
    if is_token(input) {
        return Ok((input.to_owned(), None));
    }
    let invalid = || Error::usage(INVALID);
    let url = Url::parse(input).map_err(|_| invalid())?;
    if input.len() > 2048
        || url.fragment().is_some_and(|fragment| !fragment.is_empty())
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    let token = match url.scheme() {
        "orka" if url.host_str() == Some("join") && url.port().is_none() => {
            url.path().strip_prefix('/')
        }
        "https" | "http" if url.query().is_none_or(str::is_empty) => {
            url.path().strip_prefix("/join/")
        }
        _ => None,
    }
    .filter(|token| is_token(token))
    .ok_or_else(invalid)?
    .to_owned();
    if url.scheme() != "orka" {
        let origin = link_server(&url).ok_or_else(invalid)?;
        let server = if DASHBOARD_ORIGINS.contains(&origin.as_str()) {
            DEFAULT_SERVER.to_owned()
        } else {
            origin
        };
        return Ok((token, Some(server)));
    }
    let mut servers = Vec::new();
    for (key, value) in url.query_pairs() {
        if key != "server" {
            return Err(invalid());
        }
        servers.push(value.into_owned());
    }
    let server = match servers.as_slice() {
        [] => None,
        [server] => {
            let server = config::server(server).map_err(|_| invalid())?;
            let url = Url::parse(&server)
                .ok()
                .filter(|url| url.path() == "/")
                .ok_or_else(invalid)?;
            Some(link_server(&url).ok_or_else(invalid)?)
        }
        _ => return Err(invalid()),
    };
    Ok((token, server))
}

/// Whether `text` is an invite that `join` takes.
pub fn is_invite(text: &str) -> bool {
    invite(text).is_ok()
}

fn is_token(text: &str) -> bool {
    text.len() == 48
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether this machine's stored sign-in is for `server`'s service. One that
/// has expired needs a new one, as every command that uses it says.
fn signed_in_to(config: &Config, server: &str) -> bool {
    config.session.as_ref().is_some_and(|session| {
        config::same_service(&session.server, server)
            && !days_left(&session.expires_at).is_some_and(|days| days < 0)
    })
}

/// Whether `THENCEE_TOKEN` holds a credential for `server`'s service that the
/// credential's own server accepts. A credential for another service isn't
/// sent. The invite doesn't name the token's server, so thencee takes it as
/// any command here would. Without `THENCEE_SERVER` it's Orka Cloud's, unless
/// this checkout is linked on another server or this machine is signed in to
/// one. Then thencee uses the token nowhere and says why.
fn token_accepted(server: &str) -> bool {
    match Signed::load(linked_here().ok().flatten().as_deref()) {
        Ok(mut signed) => {
            config::same_service(&signed.credential.server, server) && signed.refresh().is_ok()
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "{}", error.message);
            false
        }
    }
}

/// The invite's project, as the service's signed-out preview shows it.
struct Preview {
    name: String,
    role: Option<String>,
    expires_at: String,
}

/// The preview, or `None` from a service too old to offer one. `guessed`
/// says the server wasn't in the link, so the invite may be for another.
fn preview(api: &Api, token: &str, guessed: bool) -> Result<Option<Preview>> {
    let reply = api
        .send(
            Method::POST,
            "/v2/invites/preview",
            Some(&json!({ "token": token })),
        )
        .map_err(|(_, error)| error)?;
    match reply.status {
        200 => {
            let body = &reply.body;
            match (body["projectName"].as_str(), body["expiresAt"].as_str()) {
                (Some(name), Some(expires_at)) => Ok(Some(Preview {
                    name: name.to_owned(),
                    role: body["knowledgeRole"].as_str().map(str::to_owned),
                    expires_at: expires_at.to_owned(),
                })),
                _ => Err(Error::failed(
                    "The server returned an invalid invite preview.",
                )),
            }
        }
        410 => {
            let said = api::server_text(&reply.body);
            let mut message = if said.is_empty() {
                "This invite is no longer valid. Ask the project owner for a new invite.".to_owned()
            } else {
                said
            };
            if guessed {
                message.push_str(&format!(
                    " thencee asked {}; for an invite to another server, pass the whole invite link.",
                    api.server
                ));
            }
            Err(Error::failed(message))
        }
        // Services before the preview don't know the route, or, before
        // v0.7.4, ask for a sign-in there, which thencee never sends.
        401 | 404 | 405 => Ok(None),
        status => Err(api::failure(status, &reply.body)),
    }
}

/// "Expires in 23 hours, on 10 Dec 2026 at 18:10 UTC.", rounded as the
/// app's `inviteExpiry` rounds.
fn expiry(expires_at: &str) -> Option<String> {
    let seconds = (parse_time(expires_at)? - Utc::now()).num_seconds() as f64;
    let minutes = (seconds / 60.0).round();
    let hours = (minutes / 60.0).round();
    let left = if minutes < 1.0 {
        "less than a minute".to_owned()
    } else {
        let (count, unit) = if minutes < 60.0 {
            (minutes, "minute")
        } else if hours < 24.0 {
            (hours, "hour")
        } else {
            ((hours / 24.0).round(), "day")
        };
        let count = count as i64;
        format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
    };
    Some(format!(
        "Expires in {left}, on {}.",
        describe_date(expires_at)
    ))
}

/// Where the invite is joined in a browser, as `/v2/instance` tells it.
/// Either page signs in and joins when `joins`, and otherwise hands the
/// invite to the Orka app.
enum Page {
    /// Orka Cloud's Dashboard, at `origin`. The service's own join page
    /// sends browsers there too.
    Dashboard { origin: String, joins: bool },
    /// The service's own join page.
    Service { joins: bool },
    /// A service that didn't say.
    Unknown,
}

impl Page {
    fn read(api: &Api) -> Self {
        let Ok(instance) = api.get("/v2/instance") else {
            return Page::Unknown;
        };
        if !instance.is_object() {
            return Page::Unknown;
        }
        let joins = instance["browserJoin"]
            .as_u64()
            .is_some_and(|version| version >= 1);
        match instance["auth"]["browserOrigin"]
            .as_str()
            .and_then(|origin| config::server(origin).ok())
        {
            Some(origin) => Page::Dashboard { origin, joins },
            None => Page::Service { joins },
        }
    }
}

/// What to do after the page opens. None of it holds the invite. `app` says
/// the desktop app is installed here, which keeps the project in sync. A
/// page sent to the browser may not show, so no step says it opened.
fn next_steps(page: &Page, opened: bool, server: &str, signed_in: bool, app: bool) -> Vec<String> {
    let join = match page {
        Page::Dashboard { joins: false, .. } => {
            "This server joins projects only in the Orka app: on the invite page, choose Open Orka to join there."
        }
        Page::Service { joins: false } => {
            "This server joins projects only in the Orka app: the button on the invite page opens the invite there."
        }
        _ if opened => "Join the project on the join page in your browser.",
        _ => "Open the join link in a browser and join the project.",
    };
    // Choose projects changes the connection thencee signed in with.
    // Connecting again makes a new one, which needs a new sign-in.
    let again =
        "or connect the assistant again with the project selected, then sign thencee in again.";
    let connect = match (signed_in, page) {
        (false, _) => "Connect an assistant to Hosted MCP and choose the project when you approve it, then ask the assistant to sign in thencee and run the command it gives you.".to_owned(),
        (true, Page::Dashboard { joins, .. }) => format!(
            "Add the project to the assistant connection thencee signed in with: use Choose projects in the Orka Dashboard under Account → Cloud connections{}",
            if *joins { ", or add it on the page you see after joining." } else { "." }
        ),
        (true, Page::Service { .. }) => format!("Add the project to the assistant connection thencee signed in with: use Choose projects at {server}/hosted-mcp/connections, {again}"),
        (true, Page::Unknown) => format!("Add the project to the assistant connection thencee signed in with: use Choose projects in {}, {again}", connections_page(server)),
    };
    let link = if app {
        format!("{APP} keeps the project in sync on this machine: once you've joined, connect its folder in the app.")
    } else {
        LINK_STEP.to_owned()
    };
    vec![
        join.to_owned(),
        format!(
            "{connect} If the project isn't listed, ask its Owner to turn on assistant access."
        ),
        link,
    ]
}

/// Opens `url` with the program `BROWSER` names, or else the system's
/// opener, and says whether it took the page. The program gets the address
/// as one argument, with no shell. Under a test home only the stand-in that
/// `THENCEE_TEST_BROWSER` names runs, never your browser.
fn browse(url: &str) -> bool {
    let program = |variable: &str| {
        std::env::var_os(variable)
            .filter(|program| !program.is_empty())
            .map(Command::new)
    };
    let command = match paths::test_home() {
        Some(_) => program("THENCEE_TEST_BROWSER"),
        None => program("BROWSER").or_else(opener),
    };
    let Some(mut command) = command else {
        return false;
    };
    #[cfg(windows)]
    keep_output_from_children();
    let Ok(mut child) = command
        .arg(url)
        .env_remove(TOKEN_VARIABLE)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    // Openers hand the page over and exit. A graphical browser run directly
    // can stay open with the page, which counts as opened after 5 seconds.
    // A terminal browser gets no input or output here, so it may not show
    // the page, whatever it exits with. A second in, thencee says what it
    // waits for, on stderr so that `--json` stays as it is.
    let started = Instant::now();
    let mut said = false;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if started.elapsed() < Duration::from_secs(5) => {
                if !said && started.elapsed() >= Duration::from_secs(1) {
                    said = true;
                    let _ = writeln!(
                        io::stderr(),
                        "Waiting up to 5 seconds for {} to open the page.",
                        Path::new(command.get_program()).display()
                    );
                }
                thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => return true,
            Err(_) => return false,
        }
    }
}

/// Keeps the programs thencee starts from inheriting its stdout and stderr.
/// Windows hands a new program every handle that can be inherited, and a
/// browser that stays open with thencee's output would keep a script that
/// reads it waiting until the browser exits. A child given
/// `Stdio::inherit` still gets them, since Rust passes it copies.
#[cfg(windows)]
fn keep_output_from_children() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    for handle in [io::stdout().as_raw_handle(), io::stderr().as_raw_handle()] {
        // SAFETY: SetHandleInformation only reads the handle's value and
        // changes a flag on the handle that value names in this process.
        // thencee's standard handles stay open while it runs. A null or
        // invalid handle, as when there is no console, makes the call fail
        // without changing anything, which is fine here.
        unsafe {
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
        }
    }
}

/// The system's own way to open a link, where there is one.
fn opener() -> Option<Command> {
    let (remote, display) = session(|name| std::env::var_os(name).is_some());
    system_opener(remote, display)
}

/// Whether this session is remote, over SSH, and whether it has a display,
/// from which of their variables `set` says are set.
fn session(set: impl Fn(&str) -> bool) -> (bool, bool) {
    (
        set("SSH_CONNECTION") || set("SSH_TTY"),
        set("DISPLAY") || set("WAYLAND_DISPLAY"),
    )
}

/// The opener for a session that is `remote`, over SSH, with or without a
/// `display`: none on a Mac or Windows machine reached over SSH, which would
/// open the page on its own screen, nor on a Linux or BSD machine without a
/// graphical session.
fn system_opener(remote: bool, display: bool) -> Option<Command> {
    if cfg!(target_os = "macos") {
        (!remote).then(|| Command::new("/usr/bin/open"))
    } else if cfg!(windows) {
        (!remote).then(|| {
            let mut command = Command::new("rundll32.exe");
            command.arg("url.dll,FileProtocolHandler");
            command
        })
    } else {
        display.then(|| Command::new("xdg-open"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";

    fn parsed(input: &str) -> Option<(String, Option<String>)> {
        invite(input).ok()
    }

    /// Orka Cloud's former address is still Orka Cloud, so a sign-in at
    /// either address counts for an invite to the other.
    #[test]
    fn a_sign_in_to_orka_cloud_counts_at_either_address() {
        const FORMER: &str = "https://api.tryorka.ai";
        let session = |server: &str, expires_at: &str| -> Config {
            serde_json::from_value(json!({"session":{"server":server,"accountId":"account","expiresAt":expires_at,"grant":null,"store":"file","signedInAt":"2026-12-09T00:00:00Z"}}))
                .unwrap()
        };
        let (later, earlier) = ("2099-01-01T00:00:00Z", "2026-01-01T00:00:00Z");
        assert!(signed_in_to(&session(FORMER, later), DEFAULT_SERVER));
        assert!(signed_in_to(&session(DEFAULT_SERVER, later), FORMER));
        let self_hosted = session("https://orka.example.com", later);
        assert!(!signed_in_to(&self_hosted, DEFAULT_SERVER));
        assert!(!signed_in_to(&session(FORMER, earlier), DEFAULT_SERVER));
        assert!(!signed_in_to(&Config::default(), DEFAULT_SERVER));
    }

    #[test]
    fn invites_come_in_four_forms() {
        let token = || TOKEN.to_owned();
        assert_eq!(parsed(TOKEN), Some((token(), None)));
        assert_eq!(parsed(&format!("  {TOKEN}\n")), Some((token(), None)));
        // The service's join page, self-hosted or Orka Cloud's.
        assert_eq!(
            parsed(&format!("https://orka.example.com/join/{TOKEN}")),
            Some((token(), Some("https://orka.example.com".into())))
        );
        assert_eq!(
            parsed(&format!("https://api.tryorka.ai/join/{TOKEN}")),
            Some((token(), Some("https://api.tryorka.ai".into())))
        );
        assert_eq!(
            parsed(&format!("http://localhost:8080/join/{TOKEN}")),
            Some((token(), Some("http://localhost:8080".into())))
        );
        // Each managed Dashboard hostname links to the managed service.
        for dashboard in DASHBOARD_ORIGINS {
            assert_eq!(
                parsed(&format!("{dashboard}/join/{TOKEN}")),
                Some((token(), Some(DEFAULT_SERVER.into())))
            );
        }
        // The app's link, with or without its server.
        assert_eq!(
            parsed(&format!(
                "orka://join/{TOKEN}?server=https%3A%2F%2Forka.example.com"
            )),
            Some((token(), Some("https://orka.example.com".into())))
        );
        assert_eq!(
            parsed(&format!(
                "orka://join/{TOKEN}?server=https://orka.example.com/"
            )),
            Some((token(), Some("https://orka.example.com".into())))
        );
        assert_eq!(
            parsed(&format!("orka://join/{TOKEN}")),
            Some((token(), None))
        );
        // Like the app, an empty query or fragment counts as none.
        for input in [
            format!("https://orka.example.com/join/{TOKEN}?"),
            format!("https://orka.example.com/join/{TOKEN}#"),
            format!("https://orka.example.com/join/{TOKEN}?#"),
        ] {
            assert_eq!(
                parsed(&input),
                Some((token(), Some("https://orka.example.com".into()))),
                "{input}"
            );
        }
        for input in [
            format!("orka://join/{TOKEN}?"),
            format!("orka://join/{TOKEN}#"),
        ] {
            assert_eq!(parsed(&input), Some((token(), None)), "{input}");
        }
        // A fully qualified host names the same server.
        assert_eq!(
            parsed(&format!("https://dashboard.tryorka.ai./join/{TOKEN}")),
            Some((token(), Some(DEFAULT_SERVER.into())))
        );
        assert_eq!(
            parsed(&format!("https://orka.example.com.:8443/join/{TOKEN}")),
            Some((token(), Some("https://orka.example.com:8443".into())))
        );
        assert_eq!(
            parsed(&format!(
                "orka://join/{TOKEN}?server=https://orka.example.com./"
            )),
            Some((token(), Some("https://orka.example.com".into())))
        );
    }

    #[test]
    fn anything_else_is_refused() {
        for input in [
            String::new(),
            TOKEN[1..].to_owned(),
            TOKEN.to_uppercase(),
            format!("{TOKEN}0"),
            format!("https://orka.example.com/join/{TOKEN}?x=1"),
            format!("https://orka.example.com/join/{TOKEN}?&"),
            format!("https://orka.example.com/join/{TOKEN}#top"),
            format!("orka://join/{TOKEN}#top"),
            format!("https://orka.example.com/join/{TOKEN}/"),
            format!("https://orka.example.com/base/join/{TOKEN}"),
            format!("https://user:secret@orka.example.com/join/{TOKEN}"),
            format!("https://user@orka.example.com/join/{TOKEN}"),
            format!("https://:secret@orka.example.com/join/{TOKEN}"),
            format!("http://orka.example.com/join/{TOKEN}"),
            format!("ftp://orka.example.com/join/{TOKEN}"),
            format!("orka://join/{TOKEN}?server=https://a.test&server=https://b.test"),
            format!("orka://join/{TOKEN}?server=https://a.test&next=1"),
            format!("orka://join/{TOKEN}?server=https://a.test/base"),
            format!("orka://join/{TOKEN}?server=http://a.test"),
            format!("orka://join:1/{TOKEN}"),
            format!("orka://open/{TOKEN}"),
            format!("orka://join/{TOKEN}/more"),
            // Longer than the app accepts, though valid otherwise.
            format!(
                "orka://join/{TOKEN}?server=https://{}test",
                "a.".repeat(1100)
            ),
        ] {
            let error = invite(&input).unwrap_err();
            assert_eq!(error.kind, crate::error::Kind::Usage, "{input}");
            assert_eq!(error.message, INVALID, "{input}");
        }
    }

    #[test]
    fn expiry_reads_like_the_app() {
        let later = |seconds: i64| (Utc::now() + chrono::Duration::seconds(seconds)).to_rfc3339();
        let starts = |seconds: i64, text: &str| {
            let said = expiry(&later(seconds)).unwrap();
            assert!(said.starts_with(text), "{said}");
        };
        starts(20, "Expires in less than a minute, on ");
        starts(-60, "Expires in less than a minute, on ");
        starts(65, "Expires in 1 minute, on ");
        starts(45 * 60 + 5, "Expires in 45 minutes, on ");
        starts(23 * 3600 + 5, "Expires in 23 hours, on ");
        starts(3 * 86_400 + 5, "Expires in 3 days, on ");
        assert_eq!(expiry("soon"), None);
    }

    #[test]
    fn ssh_and_displays_are_told_by_their_variables() {
        let only = |variable: &'static str| move |name: &str| name == variable;
        assert_eq!(session(only("SSH_CONNECTION")), (true, false));
        assert_eq!(session(only("SSH_TTY")), (true, false));
        assert_eq!(session(only("DISPLAY")), (false, true));
        assert_eq!(session(only("WAYLAND_DISPLAY")), (false, true));
        assert_eq!(session(|_| false), (false, false));
    }

    #[test]
    fn no_system_opener_over_ssh() {
        // A Mac or Windows machine reached over SSH would open the page on
        // its own screen. Over SSH, Linux opens it only with X forwarding.
        assert!(system_opener(true, false).is_none());
        assert_eq!(
            system_opener(true, true).is_some(),
            !cfg!(any(target_os = "macos", windows))
        );
        assert_eq!(
            system_opener(false, false).is_some(),
            cfg!(any(target_os = "macos", windows))
        );
        assert!(system_opener(false, true).is_some());
    }

    #[test]
    fn next_steps_never_hold_the_invite() {
        let dashboard = |joins| Page::Dashboard {
            origin: "https://dashboard.example.test".into(),
            joins,
        };
        let pages = [
            dashboard(true),
            dashboard(false),
            Page::Service { joins: true },
            Page::Service { joins: false },
            Page::Unknown,
        ];
        for page in &pages {
            for opened in [false, true] {
                for signed_in in [false, true] {
                    for app in [false, true] {
                        let steps =
                            next_steps(page, opened, "https://orka.example.com", signed_in, app);
                        assert_eq!(steps.len(), 3);
                        assert!(
                            steps.iter().all(|step| !step.contains("/join/")),
                            "{steps:?}"
                        );
                    }
                }
            }
        }
    }
}
