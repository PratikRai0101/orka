//! Command-line parsing. Small on purpose: a few commands, a few options each.

use crate::commands;
use crate::error::{may_hold_secret, Error, Result};
use crate::hooks::Provider;
use std::ffi::OsString;

#[derive(Debug, PartialEq, Eq)]
pub enum DaemonAction {
    Install { engine: bool, publish: bool },
    Status,
    Uninstall,
    Run,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Help(Option<String>),
    Version,
    Login {
        ticket: String,
        server: Option<String>,
        label: Option<String>,
        replace: bool,
    },
    Logout,
    Status,
    Install {
        force: bool,
    },
    Uninstall,
    OnlyMe(commands::OnlyMeAction),
    Link {
        project: Option<String>,
    },
    Pull,
    Sync {
        project: Option<String>,
        server: Option<String>,
        account: Option<String>,
        full: bool,
        engine: bool,
        publish: bool,
        wait: Option<String>,
    },
    Approve {
        skill: String,
        project: Option<String>,
    },
    Daemon(DaemonAction),
    Hook {
        install: bool,
        provider: Provider,
    },
    Share {
        path: String,
        project: Option<String>,
    },
    Join {
        link: String,
    },
    Open {
        target: String,
        project: Option<String>,
        out: Option<String>,
        native: Option<String>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    pub command: Command,
    pub json: bool,
}

pub const USAGE: &str = "\
Usage: thencee <command> [options]

Commands:
  login --ticket <ticket> [--server <origin>] [--label <text>] [--replace]
                    Sign in with a ticket from an assistant connected to Hosted MCP
  logout            Revoke this machine's sign-in and forget it
  status            Show the sign-in, its access and expiry, and linked checkouts
  install [--force] Pin this thencee in ~/.thencee/bin for prompt hooks and background sync
  uninstall         Remove the pinned copy from ~/.thencee/bin
  only-me [status | review | off]
                    View or change automatic Only me saving for your account
  link [--project <id>]
                    Bind the current Git checkout to a project
  pull              Write the project's shared memory, instructions, skills and plans
  sync [--project <id>] [--server <origin>] [--account <id>] [--full] [--engine [--publish]] [--wait <seconds>]
                    Sync through Orka or refresh a linked checkout
  approve <skill> [--project <id>]
                    Approve the current scripts in a shared skill
  daemon <enable [--engine [--publish]] | status | uninstall>
                    Manage background sync for this user's linked checkouts
  hook install|remove claude|codex
                    Manage a local prompt hook for the linked checkout
  share <path> [--project <id>]
                    Share one memory, instruction file, skill folder or plan
  join <invite link | token>
                    Preview a project invite and open it in the browser to join
  open <handoff link | session ID> [--project <id>] [--out <file> | --native <provider>]
                    Save a Markdown handoff or make a native Team session copy

Options:
  --json            Print machine-readable JSON
  -h, --help        Show help
  -V, --version     Show the version

Exit codes: 0 ok, 1 error, 2 usage, 3 sign-in needed or expired,
4 sync blocked by the installed desktop, 5 desktop updating, 6 desktop busy,
7 background sync stopped for an updated thencee.
";

pub fn help(command: Option<&str>) -> String {
    let text = match command {
        Some("login") => "Usage: thencee login --ticket <ticket> [--server <origin>] [--label <text>] [--replace]\n\nSwaps a single-use ticket from your assistant for a 30-day credential and keeps it\nin the system keychain. --server defaults to THENCEE_SERVER or https://api.thencee.com.\nA sign-in to Orka Cloud keeps its address, https://api.tryorka.ai included,\nunless --replace comes with --server or THENCEE_SERVER.\n--replace switches to a different account or server.\n",
        Some("logout") => "Usage: thencee logout\n\nRevokes the stored credential on the server and removes it from this machine.\nLinked checkouts are kept.\n",
        Some("status") => "Usage: thencee status\n\nShows the server, account, access, expiry and linked checkouts. Works offline\nwith the last known state. Also shows the pinned copy in ~/.thencee/bin.\n",
        Some("install") => "Usage: thencee install [--force]\n\nCopies this thencee, with its engine if it has one, to ~/.thencee/bin. Prompt\nhooks and background sync run that copy, so they start without the network.\nA newer thencee that npm starts replaces it; an older one leaves it, unless\nyou use --force. Moves hooks and background sync that an earlier thencee set\nup to the copy.\n",
        Some("uninstall") => "Usage: thencee uninstall\n\nRemoves the pinned copy and ~/.thencee/bin. Prompt hooks and background sync\nthat run it stop until you install it again: remove them first with\nthencee hook remove and thencee daemon uninstall.\n",
        Some("only-me") => "Usage: thencee only-me [status | review | off]\n\nStatus shows the account’s automatic Only me setting. Review asks for your\nchoice in a terminal. Off stops automatic saves across your devices.\n",
        Some("link") => "Usage: thencee link [--project <id>]\n\nBinds the current Git checkout to a project. Without --project, thencee finds the\nproject by the checkout's Git remote.\n",
        Some("pull") => "Usage: thencee pull\n\nWrites the linked project's shared memory, instructions, skills and plans into\nthis checkout. Files you changed are kept; incoming versions go next to them.\n",
        Some("sync") => "Usage: thencee sync [--project <id>] [--server <origin>] [--account <id>] [--full] [--engine [--publish]] [--wait <seconds>]\n\nSyncs through the installed Orka app, without opening a window. Without the app,\nrefreshes the current linked checkout. Use --full to fetch all files again.\nUse --engine to run the optional standalone sync engine. Add --publish for\nautomatic Team sharing of local memories and skills in this checkout.\nThe optional --wait controls how long the full engine waits for another operation.\n",
        Some("approve") => "Usage: thencee approve <skill> [--project <id>]\n\nAsks for terminal confirmation before approving a shared skill's current scripts.\nUses the linked checkout's project unless you specify another granted project.\nUse the name or resource ID listed by thencee pull or sync.\n",
        Some("daemon") => "Usage: thencee daemon <enable [--engine [--publish]] | status | uninstall>\n\nManages background sync for your linked checkouts on a machine without Orka.\nUse --engine for checkouts set up with thencee sync --engine. Add --publish for\nbackground Team sharing of local memories and skills. Install is an alias for\nenable. Uses the sign-in saved by thencee login. The scheduler runs the copy\nthat enable pins in ~/.thencee/bin.\n",
        Some("hook") => "Usage: thencee hook install|remove claude|codex\n\nInstalls or removes the provider's local prompt hook in this linked checkout.\nThe hook runs the copy that install pins in ~/.thencee/bin. Run thencee pull\nor sync to refresh authorized project memory locally.\n",
        Some("share") => "Usage: thencee share <path> [--project <id>]\n\nShares one file or skill folder with the linked project, or with --project.\nNeeds a sign-in that can save changes.\n",
        Some("join") => "Usage: thencee join <invite link | token>\n\nShows the invite's project, role and expiry, opens the join page in your browser,\nand says what to do next. Joining happens in the browser; thencee never joins\nfor you. It prints the link too, in case the page doesn't show. A bare token goes\nto THENCEE_SERVER, the signed-in server or https://api.thencee.com.\n",
        Some("open") => "Usage: thencee open <handoff link | session ID> [--project <id>] [--out <file> | --native <codex|claude>]\n\nSaves a browser handoff link's prompt, or a team session as a Markdown handoff,\nfor a new conversation with your assistant. A link needs no sign-in. A session\nneeds a sign-in with session access and its project from the checkout or --project.\nIn a linked checkout a handoff saves to .thencee/handoffs/ and preserves earlier files.\n--out saves to the named Markdown file. On a machine without Orka, --native\nmakes a new local Codex or Claude Code session from a Team session\nin the current Git checkout. It prints the resume command.\n",
        _ => USAGE,
    };
    text.into()
}

const COMMANDS: [&str; 15] = [
    "login",
    "logout",
    "status",
    "install",
    "uninstall",
    "only-me",
    "link",
    "pull",
    "sync",
    "approve",
    "daemon",
    "hook",
    "share",
    "join",
    "open",
];
const VALUE_OPTIONS: [&str; 8] = [
    "--ticket",
    "--server",
    "--label",
    "--project",
    "--out",
    "--native",
    "--account",
    "--wait",
];

pub fn parse(raw: impl IntoIterator<Item = OsString>) -> Result<Args> {
    let mut words = Vec::new();
    for word in raw {
        words.push(
            word.into_string()
                .map_err(|_| Error::usage("Arguments must be valid UTF-8."))?,
        );
    }
    let mut json = false;
    let mut help = false;
    let mut version = false;
    let mut positional = Vec::new();
    let mut options: Vec<(String, Option<String>)> = Vec::new();
    let mut words = words.into_iter().peekable();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--" => positional.extend(words.by_ref()),
            "--json" => json = true,
            "-h" | "--help" => help = true,
            "-V" | "--version" => version = true,
            option if option.starts_with("--") => match option.split_once('=') {
                Some((name, value)) => options.push((name.to_owned(), Some(value.to_owned()))),
                None if VALUE_OPTIONS.contains(&option) => {
                    let value = words.next_if(|next| !next.starts_with("--"));
                    options.push((option.to_owned(), value));
                }
                None => options.push((option.to_owned(), None)),
            },
            option if option.starts_with('-') && option.len() > 1 => {
                return Err(unknown_option(option, None))
            }
            _ => positional.push(word),
        }
    }
    let mut positional = positional.into_iter();
    let command = positional.next();
    if version && command.is_none() {
        return Ok(Args {
            command: Command::Version,
            json,
        });
    }
    let name = match command.as_deref() {
        None => {
            return Ok(Args {
                command: Command::Help(None),
                json,
            })
        }
        Some("help") => {
            return Ok(Args {
                command: Command::Help(positional.next()),
                json,
            })
        }
        Some(name) if COMMANDS.contains(&name) => name.to_owned(),
        Some(other) => return Err(unknown_command(other)),
    };
    if help {
        return Ok(Args {
            command: Command::Help(Some(name)),
            json,
        });
    }
    let mut options = Options {
        command: &name,
        values: options,
    };
    let rest: Vec<String> = positional.collect();
    let command = match name.as_str() {
        "login" => Command::Login {
            ticket: options
                .value("--ticket")?
                .ok_or_else(|| missing(&name, "--ticket <ticket>"))?,
            server: options.value("--server")?,
            label: options.value("--label")?,
            replace: options.flag("--replace")?,
        },
        "logout" => Command::Logout,
        "status" => Command::Status,
        "install" => Command::Install {
            force: options.flag("--force")?,
        },
        "uninstall" => Command::Uninstall,
        "only-me" => Command::OnlyMe(match rest.first().map(String::as_str) {
            None | Some("status") => commands::OnlyMeAction::Status,
            Some("review") => commands::OnlyMeAction::Review,
            Some("off") => commands::OnlyMeAction::Off,
            _ => {
                return Err(Error::usage(
                    "Use `thencee only-me status`, `review` or `off`.",
                ))
            }
        }),
        "link" => Command::Link {
            project: options.value("--project")?,
        },
        "pull" => Command::Pull,
        "sync" => Command::Sync {
            project: options.value("--project")?,
            server: options.value("--server")?,
            account: options.value("--account")?,
            full: options.flag("--full")?,
            engine: options.flag("--engine")?,
            publish: options.flag("--publish")?,
            wait: options.value("--wait")?,
        },
        "approve" => Command::Approve {
            skill: rest
                .first()
                .cloned()
                .ok_or_else(|| missing(&name, "<skill>"))?,
            project: options.value("--project")?,
        },
        "daemon" => Command::Daemon(match rest.first().map(String::as_str) {
            Some("enable" | "install") => {
                let engine = options.flag("--engine")?;
                let publish = options.flag("--publish")?;
                if publish && !engine {
                    return Err(Error::usage("--publish requires --engine."));
                }
                DaemonAction::Install { engine, publish }
            }
            Some("status") => DaemonAction::Status,
            Some("uninstall") => DaemonAction::Uninstall,
            Some("run") => DaemonAction::Run,
            _ => return Err(missing(&name, "enable, status, or uninstall")),
        }),
        "hook" => {
            let install = match rest.first().map(String::as_str) {
                Some("install") => true,
                Some("remove") => false,
                _ => return Err(missing(&name, "install or remove")),
            };
            let provider = rest
                .get(1)
                .and_then(|value| Provider::parse(value))
                .ok_or_else(|| missing(&name, "claude or codex"))?;
            Command::Hook { install, provider }
        }
        "join" => Command::Join {
            link: rest
                .first()
                .cloned()
                .ok_or_else(|| missing(&name, "an invite link or token"))?,
        },
        "open" => Command::Open {
            target: rest
                .first()
                .cloned()
                .ok_or_else(|| missing(&name, "a handoff link or session ID"))?,
            project: options.value("--project")?,
            out: options.value("--out")?,
            native: options.value("--native")?,
        },
        _ => Command::Share {
            path: rest
                .first()
                .cloned()
                .ok_or_else(|| missing(&name, "a path"))?,
            project: options.value("--project")?,
        },
    };
    let expected = match name.as_str() {
        "hook" => 2,
        "share" | "join" | "open" | "approve" | "only-me" | "daemon" => 1,
        _ => 0,
    };
    if rest.len() > expected {
        // Another link would hold its token, so it isn't repeated.
        return Err(Error::usage(match name.as_str() {
            "join" => {
                "`thencee join` takes one invite link or token. Run `thencee help join`.".to_owned()
            }
            "open" => {
                "`thencee open` takes one handoff link or session ID. Run `thencee help open`."
                    .to_owned()
            }
            _ if may_hold_secret(&rest[expected]) => {
                format!("Unexpected argument for `thencee {name}`. Run `thencee help {name}`.")
            }
            _ => format!(
                "Unexpected argument `{}` for `thencee {name}`. Run `thencee help {name}`.",
                rest[expected]
            ),
        }));
    }
    options.finish()?;
    Ok(Args { command, json })
}

struct Options<'a> {
    command: &'a str,
    values: Vec<(String, Option<String>)>,
}

impl Options<'_> {
    fn take(&mut self, name: &str) -> Result<Option<Option<String>>> {
        let mut found = None;
        let mut index = 0;
        while index < self.values.len() {
            if self.values[index].0 == name {
                if found.is_some() {
                    return Err(Error::usage(format!("{name} was given more than once.")));
                }
                found = Some(self.values.remove(index).1);
            } else {
                index += 1;
            }
        }
        Ok(found)
    }

    /// An option with a value, as `--name value` or `--name=value`.
    fn value(&mut self, name: &str) -> Result<Option<String>> {
        match self.take(name)? {
            None => Ok(None),
            Some(Some(value)) if !value.is_empty() => Ok(Some(value)),
            Some(_) => Err(Error::usage(format!(
                "{name} needs a value. Run `thencee help {}`.",
                self.command
            ))),
        }
    }

    fn flag(&mut self, name: &str) -> Result<bool> {
        match self.take(name)? {
            None => Ok(false),
            Some(None) => Ok(true),
            Some(Some(_)) => Err(Error::usage(format!("{name} doesn't take a value."))),
        }
    }

    fn finish(self) -> Result<()> {
        match self.values.first() {
            Some((name, _)) => Err(unknown_option(name, Some(self.command))),
            None => Ok(()),
        }
    }
}

/// A word that isn't a command, repeated only when it can't hold a secret.
/// An invite or a handoff link gets the command that takes it.
fn unknown_command(word: &str) -> Error {
    let message = if commands::is_invite(word) {
        "That looks like an invite. To join its project, run `thencee join` with it."
    } else if word.contains("://") && word.contains("/handoff/") {
        "That looks like a handoff link. To save its handoff, run `thencee open` with it."
    } else if may_hold_secret(word) {
        "Unknown command. Run `thencee help` for the list."
    } else {
        return Error::usage(format!(
            "Unknown command `{word}`. Run `thencee help` for the list."
        ));
    };
    Error::usage(message)
}

/// An option that isn't one, repeated only when it can't hold a secret.
fn unknown_option(name: &str, command: Option<&str>) -> Error {
    let name = if may_hold_secret(name) {
        String::new()
    } else {
        format!(" {name}")
    };
    match command {
        Some(command) => Error::usage(format!(
            "Unknown option{name} for `thencee {command}`. Run `thencee help {command}`."
        )),
        None => Error::usage(format!(
            "Unknown option{name}. Run `thencee help` for usage."
        )),
    }
}

fn missing(command: &str, what: &str) -> Error {
    Error::usage(format!(
        "`thencee {command}` needs {what}. Run `thencee help {command}`."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_words(words: &[&str]) -> Result<Args> {
        parse(words.iter().map(OsString::from))
    }

    #[test]
    fn options_take_values_both_ways() {
        let parsed = parse_words(&[
            "login",
            "--ticket=thencee_ticket_x",
            "--server",
            "https://example.com",
            "--json",
            "--replace",
        ])
        .unwrap();
        assert!(parsed.json);
        assert_eq!(
            parsed.command,
            Command::Login {
                ticket: "thencee_ticket_x".into(),
                server: Some("https://example.com".into()),
                label: None,
                replace: true,
            }
        );
    }

    #[test]
    fn share_takes_one_path() {
        assert_eq!(
            parse_words(&["share", "AGENTS.md", "--project", "p"])
                .unwrap()
                .command,
            Command::Share {
                path: "AGENTS.md".into(),
                project: Some("p".into())
            }
        );
        assert_eq!(
            parse_words(&["share", "--", "-odd.md"]).unwrap().command,
            Command::Share {
                path: "-odd.md".into(),
                project: None
            }
        );
        assert!(parse_words(&["share", "a", "b"]).is_err());
    }

    #[test]
    fn join_takes_one_link() {
        assert_eq!(
            parse_words(&["join", "orka://join/t?server=https://x.test", "--json"])
                .unwrap()
                .command,
            Command::Join {
                link: "orka://join/t?server=https://x.test".into()
            }
        );
        for words in [
            &["join"][..],
            &["join", "a", "b"],
            &["join", "t", "--project", "p"],
        ] {
            let error = parse_words(words).unwrap_err();
            assert_eq!(error.kind, crate::error::Kind::Usage, "{words:?}");
        }
        // A second link holds its token, so the error doesn't repeat it.
        let error = parse_words(&["join", "a", "second-token"]).unwrap_err();
        assert_eq!(
            error.message,
            "`thencee join` takes one invite link or token. Run `thencee help join`."
        );
    }

    #[test]
    fn open_takes_one_target_and_its_options() {
        assert_eq!(
            parse_words(&["open", "s", "--out=a.md", "--project", "p"])
                .unwrap()
                .command,
            Command::Open {
                target: "s".into(),
                project: Some("p".into()),
                out: Some("a.md".into()),
                native: None,
            }
        );
        for words in [
            &["open"][..],
            &["open", "a", "b"],
            &["open", "s", "--out"],
            &["open", "s", "--label", "x"],
        ] {
            let error = parse_words(words).unwrap_err();
            assert_eq!(error.kind, crate::error::Kind::Usage, "{words:?}");
        }
        let error = parse_words(&["open", "s", "second-token"]).unwrap_err();
        assert_eq!(
            error.message,
            "`thencee open` takes one handoff link or session ID. Run `thencee help open`."
        );
    }

    #[test]
    fn usage_errors_are_reported() {
        for words in [
            &["login"][..],
            &["login", "--ticket"],
            &["pull", "--project", "p"],
            &["status", "extra"],
            &["frobnicate"],
            &["link", "--project", "a", "--project", "b"],
            &["logout", "-x"],
            &["login", "--ticket", "t", "--replace=yes"],
        ] {
            let error = parse_words(words).unwrap_err();
            assert_eq!(error.kind, crate::error::Kind::Usage, "{words:?}");
        }
    }

    #[test]
    fn usage_errors_never_repeat_a_link_or_token() {
        const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";
        let message = |words: &[&str]| parse_words(words).unwrap_err().message;
        // An invite, without a command, gets the command that takes it.
        for invite in [
            TOKEN.to_owned(),
            format!("https://orka.example.com/join/{TOKEN}"),
            format!("orka://join/{TOKEN}?server=https://orka.example.com"),
        ] {
            assert_eq!(
                message(&[&invite, "--json"]),
                "That looks like an invite. To join its project, run `thencee join` with it.",
                "{invite}"
            );
        }
        let handoff = format!("https://dashboard.tryorka.ai/handoff/{}", "a1".repeat(32));
        assert_eq!(
            message(&[&handoff]),
            "That looks like a handoff link. To save its handoff, run `thencee open` with it."
        );
        // Nothing else that may hold a secret is repeated either.
        let secrets = [
            format!("https://orka.example.com/join/{TOKEN}?x=1"),
            "https://example.com/reset?key=secret".to_owned(),
            "thencee_ticket_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned(),
            "thencee_cli_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned(),
            "Zm9vYmFyYmF6cXV4cXV1eGNvcmdlZ3JhdWx0Z2FycGx5".to_owned(),
            // An invite link without its https://, a token with the
            // sentence's punctuation, and a variable typed as a word.
            format!("orka.example.com/join/{TOKEN}"),
            format!("{TOKEN}."),
            format!("{TOKEN},"),
            "THENCEE_TOKEN=thencee_cli_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned(),
        ];
        for secret in &secrets {
            assert_eq!(
                message(&[secret]),
                "Unknown command. Run `thencee help` for the list.",
                "{secret}"
            );
            for words in [&["status", secret][..], &["share", "a.md", secret]] {
                let said = message(words);
                assert!(!said.contains(secret.as_str()), "{said}");
                assert!(
                    said.starts_with("Unexpected argument for `thencee "),
                    "{said}"
                );
            }
        }
        for (words, command) in [
            (&["status", TOKEN][..], "status"),
            (&["link", &handoff], "link"),
        ] {
            assert_eq!(
                message(words),
                format!(
                    "Unexpected argument for `thencee {command}`. Run `thencee help {command}`."
                )
            );
        }
        // Nor is an option that may be one.
        let option = format!("-{TOKEN}");
        for words in [&[option.as_str()][..], &["status", &option]] {
            assert_eq!(
                message(words),
                "Unknown option. Run `thencee help` for usage.",
                "{words:?}"
            );
        }
        for option in [format!("--{TOKEN}"), format!("--{TOKEN}=x")] {
            assert_eq!(
                message(&["status", &option]),
                "Unknown option for `thencee status`. Run `thencee help status`.",
                "{option}"
            );
        }
        // An option's value is never repeated.
        let said = message(&["status", &format!("--key={TOKEN}")]);
        assert_eq!(
            said,
            "Unknown option --key for `thencee status`. Run `thencee help status`."
        );
        // Other words still show, to point at the typo.
        assert_eq!(
            message(&["frobnicate"]),
            "Unknown command `frobnicate`. Run `thencee help` for the list."
        );
        assert_eq!(
            message(&["status", "extra"]),
            "Unexpected argument `extra` for `thencee status`. Run `thencee help status`."
        );
        assert_eq!(
            message(&["status", "--porject"]),
            "Unknown option --porject for `thencee status`. Run `thencee help status`."
        );
        assert_eq!(
            message(&["-x"]),
            "Unknown option -x. Run `thencee help` for usage."
        );
    }

    #[test]
    fn install_takes_force_and_uninstall_nothing() {
        assert_eq!(
            parse_words(&["install"]).unwrap().command,
            Command::Install { force: false }
        );
        assert_eq!(
            parse_words(&["install", "--force", "--json"])
                .unwrap()
                .command,
            Command::Install { force: true }
        );
        assert_eq!(
            parse_words(&["uninstall"]).unwrap().command,
            Command::Uninstall
        );
        for words in [
            &["install", "now"][..],
            &["install", "--force=yes"],
            &["uninstall", "--force"],
        ] {
            let error = parse_words(words).unwrap_err();
            assert_eq!(error.kind, crate::error::Kind::Usage, "{words:?}");
        }
    }

    #[test]
    fn help_and_version_win() {
        assert_eq!(
            parse_words(&["pull", "--help"]).unwrap().command,
            Command::Help(Some("pull".into()))
        );
        assert_eq!(parse_words(&[]).unwrap().command, Command::Help(None));
        assert_eq!(parse_words(&["-V"]).unwrap().command, Command::Version);
        assert_eq!(
            parse_words(&["help", "share"]).unwrap().command,
            Command::Help(Some("share".into()))
        );
    }
}
