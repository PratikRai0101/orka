//! Account-wide Only me capture. The service owns the notice and settings.

use super::{describe_date, Output, Signed};
use crate::api::Api;
use crate::approvals;
use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{self, Write as _};

const SETTINGS: &str = "/v2/cloud/private-cloud-settings";

#[derive(Debug, PartialEq, Eq)]
pub enum OnlyMeAction {
    Status,
    Review,
    Off,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    allow_mcp_read: bool,
    capture_items: bool,
    capture_kinds: Vec<CaptureKind>,
    capture_notice_at: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum CaptureKind {
    Session,
    Skill,
    Memory,
}

impl CaptureKind {
    fn key(&self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Skill => "skill",
            Self::Memory => "memory",
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Session => "sessions",
            Self::Skill => "skills",
            Self::Memory => "memories and instructions",
        }
    }
}

struct Capture {
    automatic: bool,
    settings: Settings,
}

impl Capture {
    fn read(api: &Api) -> Result<Option<Self>> {
        let instance = api.get("/v2/instance")?;
        if instance["itemCapture"] != 1 {
            return Ok(None);
        }
        Ok(Some(Self {
            automatic: instance["automaticItemCapture"] == 1,
            settings: settings(api.get(SETTINGS)?)?,
        }))
    }

    fn update(&mut self, api: &Api, fields: Value) -> Result<()> {
        self.settings = settings(api.post(SETTINGS, &fields)?)?;
        Ok(())
    }

    fn off(&mut self, api: &Api) -> Result<()> {
        self.update(api, json!({"captureItems": false}))?;
        if self.settings.capture_items {
            return Err(Error::failed(
                "Couldn't confirm that Only me saving stopped.",
            ));
        }
        Ok(())
    }

    fn can_save(&self, grant: &Value) -> bool {
        self.automatic
            && self.settings.allow_mcp_read
            && grant["write"] == true
            && grant["personal"] == true
            && grant["kinds"].as_array().is_some_and(|allowed| {
                self.settings
                    .capture_kinds
                    .iter()
                    .any(|kind| allowed.iter().any(|item| item == kind.key()))
            })
    }

    fn needs_notice(&self, grant: &Value) -> bool {
        self.settings.capture_items
            && self.settings.capture_notice_at.is_none()
            && self.can_save(grant)
    }

    fn kinds(&self) -> String {
        self.settings
            .capture_kinds
            .iter()
            .map(CaptureKind::label)
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn review(&mut self, api: &Api, grant: &Value) -> Result<()> {
        if !self.needs_notice(grant) {
            return Ok(());
        }
        let mut stderr = io::stderr().lock();
        writeln!(
            stderr,
            "Orka can automatically save your {} to your account as Only me.\nConnected assistants can use these items if you give them Only me access.\nThis choice applies across your devices.",
            self.kinds(),
        )
        .and_then(|()| {
            write!(stderr, "Keep saving on [k], turn it off [o], or decide later [Enter]: ")?;
            stderr.flush()
        })
        .map_err(|_| Error::failed("Couldn't show the Only me saving notice."))?;
        let mut answer = String::new();
        io::stdin()
            .read_line(&mut answer)
            .map_err(|_| Error::failed("Couldn't read your Only me saving choice."))?;
        match answer.trim().to_ascii_lowercase().as_str() {
            // The account already has capture on by default. Acknowledge only
            // the notice so an opt-out on another device remains in effect.
            "k" | "keep" => {
                self.update(api, json!({"noticeSeen": true}))?;
                if self.settings.capture_notice_at.is_none() {
                    return Err(Error::failed(
                        "Couldn't confirm your Only me saving choice.",
                    ));
                }
                Ok(())
            }
            "o" | "off" => self.off(api),
            _ => Ok(()),
        }
    }

    fn output(&self, grant: &Value) -> Output {
        let can_save = self.can_save(grant);
        let state = if !self.settings.capture_items {
            "off"
        } else if self.settings.capture_kinds.is_empty() {
            "no_kinds"
        } else if !can_save {
            "unavailable"
        } else if self.settings.capture_notice_at.is_none() {
            "notice_required"
        } else {
            "on"
        };
        let summary = match state {
            "off" => "Automatic Only me saving is off across your devices.".to_owned(),
            "no_kinds" => "Automatic Only me saving has no item kinds selected.".to_owned(),
            "unavailable" if !self.automatic => "This server doesn't yet support automatic Only me saving.".to_owned(),
            "unavailable" if !self.settings.allow_mcp_read => "Only me access for assistants and thencee is paused in your account.".to_owned(),
            "unavailable" => "This sign-in needs write access and permission to use the selected Only me items.".to_owned(),
            "notice_required" => format!(
                "Automatic Only me saving awaits your choice. Run `thencee only-me review` in your terminal.\nSelected items: {}.",
                self.kinds()
            ),
            _ => format!("Automatic Only me saving is on for {}.", self.kinds()),
        };
        let mut text = format!("{summary}\n");
        if let Some(at) = &self.settings.capture_notice_at {
            text.push_str(&format!("Notice acknowledged {}.\n", describe_date(at)));
        }
        Output::new(
            text,
            json!({
                "supported": true,
                "automaticCaptureSupported": self.automatic,
                "state": state,
                "canChange": grant["write"] == true,
                "settings": self.settings,
            }),
        )
    }
}

fn settings(value: Value) -> Result<Settings> {
    if !value.get("captureNoticeAt").is_some_and(|notice| {
        notice.is_null()
            || notice
                .as_str()
                .is_some_and(|date| super::parse_time(date).is_some())
    }) {
        return Err(Error::failed(
            "The server returned invalid Only me settings.",
        ));
    }
    serde_json::from_value(value)
        .map_err(|_| Error::failed("The server returned invalid Only me settings."))
}

pub fn only_me(action: OnlyMeAction, json: bool) -> Result<Output> {
    if action == OnlyMeAction::Review && !approvals::terminal(json) {
        return Err(Error::usage("Run `thencee only-me review` in your own terminal. For scripts, use `thencee only-me status --json` or `thencee only-me off --json`."));
    }
    let mut signed = Signed::load(None)?;
    let grant = signed.refresh()?["grant"].clone();
    let Some(mut capture) = Capture::read(&signed.api)? else {
        let text = "This server doesn't offer Only me saving settings.";
        return if action == OnlyMeAction::Status {
            Ok(Output::new(
                format!("{text}\n"),
                json!({"supported": false, "state": "unsupported"}),
            ))
        } else {
            Err(Error::failed(text))
        };
    };
    match action {
        OnlyMeAction::Status => {}
        OnlyMeAction::Review => capture.review(&signed.api, &grant)?,
        OnlyMeAction::Off => {
            if grant["write"] != true {
                return Err(Error::failed(
                    "This thencee sign-in is read-only. Use Orka settings to turn off automatic Only me saving.",
                ));
            }
            capture.off(&signed.api)?;
        }
    }
    Ok(capture.output(&grant))
}

/// Show the notice before a full engine pass can automatically save anything. Headless clients
/// never read a choice from stdin. The desktop and the service both require
/// a previously acknowledged notice on the account before automatic saves.
pub(super) fn review_before_full_sync(api: &Api, grant: &Value, json: bool) -> Result<()> {
    if approvals::terminal(json) {
        if let Some(mut capture) = Capture::read(api)? {
            capture.review(api, grant)?;
        }
    }
    Ok(())
}
