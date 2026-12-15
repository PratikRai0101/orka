use crate::{
    db,
    settings::{DEVICE_OPT_OUT, OPT_OUT},
    sync,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        LazyLock,
    },
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

const BATCH_LIMIT: usize = 16;
const CAPABILITY_LIMIT: usize = 4096;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
const SUPPORTED_TTL: Duration = Duration::from_secs(120);
const UNAVAILABLE_TTL: Duration = Duration::from_secs(300);
const FAILURE_COOLDOWN: Duration = Duration::from_secs(45);

#[derive(Clone, Deserialize, Serialize)]
pub(crate) enum UsageEvent {
    #[serde(rename = "screen:projects")]
    Projects,
    #[serde(rename = "screen:sessions")]
    Sessions,
    #[serde(rename = "screen:memories")]
    Memories,
    #[serde(rename = "screen:plans")]
    Plans,
    #[serde(rename = "screen:skills")]
    Skills,
    #[serde(rename = "screen:reviews")]
    Reviews,
    #[serde(rename = "screen:members")]
    Members,
    #[serde(rename = "screen:settings")]
    Settings,
    #[serde(rename = "screen:logs")]
    Logs,
    #[serde(rename = "feature:session_resumed")]
    SessionResumed,
    #[serde(rename = "feature:skill_imported")]
    SkillImported,
    #[serde(rename = "feature:memory_shared")]
    MemoryShared,
    #[serde(rename = "feature:settings_saved")]
    SettingsSaved,
    #[serde(rename = "feature:skill_shared")]
    SkillShared,
    #[serde(rename = "feature:plan_shared")]
    PlanShared,
    #[serde(rename = "feature:session_shared")]
    SessionShared,
    #[serde(rename = "feature:source_connected")]
    SourceConnected,
    #[serde(rename = "feature:review_decided")]
    ReviewDecided,
    #[serde(rename = "feature:session_forked")]
    SessionForked,
    #[serde(untagged)]
    Catalogue(CatalogueSignal),
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub(crate) struct CatalogueSignal(String);

impl TryFrom<String> for CatalogueSignal {
    type Error = &'static str;
    fn try_from(wire: String) -> Result<Self, Self::Error> {
        if valid_signal("desktop", &wire) {
            Ok(Self(wire))
        } else {
            Err("Unknown desktop usage signal")
        }
    }
}

fn valid_signal(origin: &str, wire: &str) -> bool {
    if wire.len() > 128 {
        return false;
    }
    let mut parts = wire.split(':');
    let Some(name) = parts.next() else {
        return false;
    };
    for row in include_str!("product-events.txt").lines() {
        let mut fields = row.split_ascii_whitespace();
        if !fields
            .next()
            .is_some_and(|origins| origins.split(',').any(|value| value == origin))
            || fields.next() != Some(name)
        {
            continue;
        }
        return fields.all(|field| {
            let Some((_, choices)) = field.split_once('=') else {
                return false;
            };
            parts
                .next()
                .is_some_and(|value| choices.split(',').any(|choice| choice == value))
        }) && parts.next().is_none();
    }
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum UsageSupport {
    Disabled,
    Standard,
    Expanded,
    Catalogue,
    Onboarding,
    Surfaces,
}

// Older catalogues list these signals without dimensions.
const SURFACE_DIMENSIONS: [&str; 3] = ["conflict_resolved", "session_resumed", "session_forked"];
/// Rows that event set 5 added. Earlier catalogues reject them.
const SURFACE_EVENTS: [&str; 3] = [
    "plugin_install_finished",
    "sync_background_failed",
    "perf_sync_cycle",
];

const ONBOARDING_EVENTS: [&str; 7] = [
    "onboarding_step_shown",
    "onboarding_step_completed",
    "onboarding_step_skipped",
    "onboarding_control_used",
    "onboarding_toast_shown",
    "onboarding_choice_made",
    "onboarding_finished",
];

impl UsageSupport {
    fn from_instance(value: &Value) -> Self {
        if value["version"] != 1
            || !value["auth"].is_object()
            || value["mode"] != "cloud"
            || value["desktopUsageAnalytics"] != 1
        {
            return Self::Disabled;
        }
        if value["desktopUsageEventSet"].as_u64().is_some_and(|set| set >= 5) {
            return Self::Surfaces;
        }
        if value["desktopUsageEventSet"]
            .as_u64()
            .is_some_and(|set| set >= 4)
        {
            return Self::Onboarding;
        }
        if value["desktopUsageEventSet"]
            .as_u64()
            .is_some_and(|set| set >= 3)
        {
            return Self::Catalogue;
        }
        if value["desktopUsageEventSet"]
            .as_u64()
            .is_some_and(|set| set >= 2)
        {
            Self::Expanded
        } else {
            Self::Standard
        }
    }

    fn accepts(self, event: &UsageEvent) -> bool {
        match self {
            Self::Disabled => false,
            Self::Standard => matches!(
                event,
                UsageEvent::Projects
                    | UsageEvent::Sessions
                    | UsageEvent::Memories
                    | UsageEvent::Plans
                    | UsageEvent::Skills
                    | UsageEvent::Reviews
                    | UsageEvent::Members
                    | UsageEvent::Settings
                    | UsageEvent::SessionResumed
                    | UsageEvent::SkillImported
                    | UsageEvent::MemoryShared
            ),
            Self::Expanded => !matches!(event, UsageEvent::Catalogue(_)),
            Self::Catalogue => !matches!(
                event,
                UsageEvent::Catalogue(signal)
                    if ONBOARDING_EVENTS.contains(&signal.0.split(':').next().unwrap_or_default())
            ),
            Self::Onboarding | Self::Surfaces => true,
        }
    }
    fn translate(self, events: Vec<UsageEvent>) -> Vec<UsageEvent> {
        events
            .into_iter()
            .map(|event| {
                if self < Self::Surfaces {
                    if let UsageEvent::Catalogue(signal) = &event {
                        let name = signal.0.split(':').next().unwrap_or_default();
                        if SURFACE_DIMENSIONS.contains(&name) {
                            return UsageEvent::Catalogue(CatalogueSignal(name.to_owned()));
                        }
                    }
                }
                event
            })
            .filter_map(|event| {
                if self < Self::Catalogue {
                    legacy_event(event)
                } else {
                    Some(event)
                }
            })
            .filter(|event| self.accepts(event))
            .collect()
    }


    /// Rewrites a batch into what this service accepts.
    fn translate(self, events: Vec<UsageEvent>) -> Vec<UsageEvent> {
        events
            .into_iter()
            .filter_map(|event| {
                let UsageEvent::Catalogue(signal) = event else {
                    return Some(event);
                };
                let name = signal.0.split(':').next().unwrap_or_default();
                if self < Self::Surfaces && SURFACE_EVENTS.contains(&name) {
                    return None;
                }
                let wire = if self < Self::Surfaces && SURFACE_DIMENSIONS.contains(&name) {
                    name
                } else {
                    &signal.0
                };
                if self >= Self::Catalogue {
                    return Some(UsageEvent::Catalogue(CatalogueSignal(wire.to_owned())));
                }
                Some(match wire {
                    "project_home_viewed" | "project_list_viewed" => UsageEvent::Projects,
                    "resource_list_viewed:session" => UsageEvent::Sessions,
                    "resource_list_viewed:memory" => UsageEvent::Memories,
                    "resource_list_viewed:plan" => UsageEvent::Plans,
                    "resource_list_viewed:skill" => UsageEvent::Skills,
                    "review_list_viewed" => UsageEvent::Reviews,
                    "settings_section_viewed:members" | "member_list_viewed" => UsageEvent::Members,
                    "settings_section_viewed:account" => UsageEvent::Settings,
                    "project_logs_viewed" => UsageEvent::Logs,
                    "env_list_viewed" => UsageEvent::Envs,
                    "review_approved" | "review_rejected" => UsageEvent::ReviewDecided,
                    "session_resumed" => UsageEvent::SessionResumed,
                    "session_forked" => UsageEvent::SessionForked,
                    value
                        if value.starts_with("settings_")
                            && (value.contains("_changed") || value.ends_with("_saved")) =>
                    {
                        UsageEvent::SettingsSaved
                    }
                    _ => return None,
                })
            })
            .filter(|event| self.accepts(event))
            .collect()
    }
}

struct Capability {
    origin: String,
    until: Instant,
    support: UsageSupport,
}

#[derive(Default)]
struct UsageTransport {
    capability: Option<Capability>,
}

static TRANSPORT: Mutex<UsageTransport> = Mutex::const_new(UsageTransport { capability: None });
static CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .ok()
});

async fn probe_usage(origin: &str) -> Option<UsageSupport> {
    let mut response = CLIENT
        .as_ref()?
        .get(format!("{}/v2/instance", origin.trim_end_matches('/')))
        .send()
        .await
        .ok()?;
    if matches!(response.status().as_u16(), 401 | 404) {
        return Some(UsageSupport::Disabled);
    }
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|size| size > CAPABILITY_LIMIT as u64)
    {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > CAPABILITY_LIMIT - body.len() {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    let capabilities = serde_json::from_slice(&body).ok()?;
    Some(UsageSupport::from_instance(&capabilities))
}

impl UsageTransport {
    fn remember(&mut self, origin: &str, support: UsageSupport, ttl: Duration) {
        self.capability = Some(Capability {
            origin: origin.to_owned(),
            until: Instant::now() + ttl,
            support,
        });
    }

    async fn support(&mut self, origin: &str) -> UsageSupport {
        if let Some(capability) = &self.capability {
            if capability.origin == origin && capability.until > Instant::now() {
                return capability.support;
            }
        }
        let (support, ttl) = match probe_usage(origin).await {
            Some(UsageSupport::Disabled) => (UsageSupport::Disabled, UNAVAILABLE_TTL),
            Some(support) => (support, SUPPORTED_TTL),
            None => (UsageSupport::Disabled, FAILURE_COOLDOWN),
        };
        self.remember(origin, support, ttl);
        support
    }
}

fn valid_batch(events: &[UsageEvent]) -> bool {
    (1..=BATCH_LIMIT).contains(&events.len())
}

fn legacy_event(event: UsageEvent) -> Option<UsageEvent> {
    let UsageEvent::Catalogue(signal) = &event else {
        return Some(event);
    };
    Some(match signal.0.as_str() {
        "project_home_viewed" | "project_list_viewed" => UsageEvent::Projects,
        "resource_list_viewed:session" => UsageEvent::Sessions,
        "resource_list_viewed:memory" => UsageEvent::Memories,
        "resource_list_viewed:plan" => UsageEvent::Plans,
        "resource_list_viewed:skill" => UsageEvent::Skills,
        "review_list_viewed" => UsageEvent::Reviews,
        "settings_section_viewed:members" | "member_list_viewed" => UsageEvent::Members,
        "settings_section_viewed:account" => UsageEvent::Settings,
        "project_logs_viewed" => UsageEvent::Logs,
        "review_approved" | "review_rejected" => UsageEvent::ReviewDecided,
        value
            if value.starts_with("settings_")
                && (value.contains("_changed") || value.ends_with("_saved")) =>
        {
            UsageEvent::SettingsSaved
        }
        "session_resumed" => UsageEvent::SessionResumed,
        "session_forked" => UsageEvent::SessionForked,
        "skill_imported" => UsageEvent::SkillImported,
        "memory_shared" => UsageEvent::MemoryShared,
        "skill_shared" => UsageEvent::SkillShared,
        "plan_shared" => UsageEvent::PlanShared,
        "session_shared" => UsageEvent::SessionShared,
        "source_connected" => UsageEvent::SourceConnected,
        _ => return None,
    })
}

/// The account mirror wins; before the first pull, or with no account, the last choice made on this Mac applies.
/// Storage that cannot be read counts as opted out.
fn opted_out(account: bool) -> bool {
    let read = || -> db::Result<bool> {
        if account {
            if let Value::Bool(value) = db::get(&db::open()?, OPT_OUT)? {
                return Ok(value);
            }
        }
        Ok(db::global_setting(DEVICE_OPT_OUT)? == true)
    };
    read().unwrap_or(true)
}

async fn submit_usage(
    events: Vec<UsageEvent>,
    account_id: String,
    service_origin: String,
    connector: bool,
) -> bool {
    if !valid_batch(&events)
        || !db::matches_cloud_account(&account_id, &service_origin).unwrap_or(false)
        || db::validate_url(&service_origin).is_err()
        || opted_out(true)
    {
        return false;
    }

    let Ok(mut transport) = TRANSPORT.try_lock() else {
        return false;
    };
    let support = transport.support(&service_origin).await;
    if connector && support < UsageSupport::Catalogue {
        return false;
    }
    let events = support.translate(events);
    if events.is_empty() {
        return false;
    }

    let Ok(Some(token)) = crate::host::get()
        .tokens()
        .fresh_token(&account_id, &service_origin)
    else {
        return false;
    };
    if !db::matches_cloud_account(&account_id, &service_origin).unwrap_or(false) {
        return false;
    }

    let Some(client) = CLIENT.as_ref() else {
        return false;
    };
    let sent = client
        .post(format!(
            "{}/v2/analytics/{}",
            service_origin.trim_end_matches('/'),
            if connector { "connector" } else { "desktop" }
        ))
        .header(sync::DESKTOP_VERSION_HEADER, env!("CARGO_PKG_VERSION"))
        .bearer_auth(token)
        .json(&json!({ "events": events }))
        .send()
        .await
        .is_ok_and(|response| response.status() == reqwest::StatusCode::NO_CONTENT);
    if !sent {
        transport.remember(&service_origin, UsageSupport::Disabled, FAILURE_COOLDOWN);
    }
    sent
}

pub(crate) fn lifecycle(config: &Value, event: &'static str) {
    if config["mode"] == "self-hosted" || opted_out(false) {
        return;
    }
    let Some(origin) = config["apiUrl"]
        .as_str()
        .filter(|s| db::validate_url(s).is_ok())
        .map(str::to_owned)
    else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        let Ok(mut transport) = TRANSPORT.try_lock() else {
            return;
        };
        if transport.support(&origin).await < UsageSupport::Catalogue {
            return;
        }
        if let Some(client) = CLIENT.as_ref() {
            let _ = client
                .post(format!(
                    "{}/v2/analytics/lifecycle",
                    origin.trim_end_matches('/')
                ))
                .header(sync::DESKTOP_VERSION_HEADER, env!("CARGO_PKG_VERSION"))
                .json(&json!({"events":[event]}))
                .send()
                .await;
        }
    });
}
static CONTEXT_CALL: AtomicBool = AtomicBool::new(false);
static CLI_OUTCOME: std::sync::OnceLock<(String, String, &'static str)> =
    std::sync::OnceLock::new();

/// Marks this process as an agent's `--orka-context` call, which exits as
/// soon as it prints its result. From then on, `governance_event` holds the
/// outcome for `finish_context` instead of sending it in the background.
pub(crate) fn start_context() {
    CONTEXT_CALL.store(true, Ordering::Relaxed);
}

/// Sends the outcome of a governance action, or holds it for
/// `finish_context` after `start_context`.
pub(crate) fn governance_event(account: &str, origin: &str, name: &'static str) {
    if CONTEXT_CALL.load(Ordering::Relaxed) {
        let _ = CLI_OUTCOME.set((account.to_owned(), origin.to_owned(), name));
    } else {
        native_event(account, origin, name);
    }
}

/// Sends the outcome held since `start_context`, waiting up to 750 ms.
pub(crate) async fn finish_context() {
    if let Some((account, origin, name)) = CLI_OUTCOME.get() {
        let event = UsageEvent::Catalogue(CatalogueSignal((*name).to_owned()));
        let _ = tokio::time::timeout(
            Duration::from_millis(750),
            submit_usage(vec![event], account.clone(), origin.clone(), false),
        )
        .await;
    }
}

pub(crate) fn native_event(account: &str, origin: &str, name: &'static str) {
    native_events(account, origin, &[name], None);
}

/// Sends `names` in one batch, since separate sends race for the transport and
/// the loser is dropped. `limited` joins the batch while its key is due, and its
/// key is held for the window only once the batch is delivered.
pub(crate) fn native_events(
    account: &str,
    origin: &str,
    names: &[&str],
    limited: Option<crate::host::LimitedSignal>,
) {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let (events, hold) = native_batch(account, origin, names, limited);
    if events.is_empty() {
        return;
    }
    let Ok(slot) = SLOTS.try_acquire() else {
        return;
    };
    let (account, origin) = (account.to_owned(), origin.to_owned());
    tauri::async_runtime::spawn(async move {
        let _slot = slot;
        if submit_usage(events, account.clone(), origin.clone(), false).await {
            if let Some((key, window)) = hold {
                due(&account, &origin, &key, Some(window));
            }
        }
    });
}

fn native_batch(
    account: &str,
    origin: &str,
    names: &[&str],
    limited: Option<crate::host::LimitedSignal>,
) -> (Vec<UsageEvent>, Option<(String, Duration)>) {
    let limited = limited
        .filter(|(name, key, _)| valid_signal("desktop", name) && due(account, origin, key, None));
    let mut events: Vec<_> = names
        .iter()
        .filter(|name| valid_signal("desktop", name))
        .map(|name| UsageEvent::Catalogue(CatalogueSignal((*name).to_owned())))
        .collect();
    let hold = limited.map(|(name, key, window)| {
        events.push(UsageEvent::Catalogue(CatalogueSignal(name)));
        (key, window)
    });
    (events, hold)
}

/// Whether an account's limited `key` may go out now. With `hold`, it then waits
/// that long. A full table drops the signal.
fn due(account: &str, origin: &str, key: &str, hold: Option<Duration>) -> bool {
    use std::collections::HashMap;
    type Recent = HashMap<(String, String, String), Instant>;
    static RECENT: LazyLock<std::sync::Mutex<Recent>> = LazyLock::new(Default::default);
    let Ok(mut recent) = RECENT.lock() else {
        return false;
    };
    let now = Instant::now();
    recent.retain(|_, until| *until > now);
    let key = (account.to_owned(), origin.to_owned(), key.to_owned());
    if recent.len() >= 256 || recent.contains_key(&key) {
        return false;
    }
    if let Some(hold) = hold {
        recent.insert(key, now + hold);
    }
    true
}

pub(crate) fn connector_result(account: &str, origin: &str, tool: &str, success: bool) {
    let outcome = if success { "completed" } else { "failed" };
    let wire = format!("connector_tool_{outcome}:{tool}");
    if !valid_signal("connector", &wire)
        || !due(account, origin, &wire, Some(Duration::from_secs(300)))
    {
        return;
    }
    let (account, origin) = (account.to_owned(), origin.to_owned());
    tokio::spawn(async move {
        let semantic = match wire.as_str() {
            "connector_tool_completed:get_project_context" => Some("context_retrieved"),
            "connector_tool_completed:repair_sync" => Some("sync_repair_completed"),
            "connector_tool_failed:repair_sync" => Some("sync_repair_failed"),
            _ => None,
        };
        let mut events = vec![UsageEvent::Catalogue(CatalogueSignal(wire))];
        if let Some(event) = semantic {
            events.push(UsageEvent::Catalogue(CatalogueSignal(event.into())));
        }
        submit_usage(events, account, origin, true).await;
    });
}

#[tauri::command]
pub(crate) async fn record_desktop_usage(
    window: tauri::WebviewWindow,
    events: Vec<UsageEvent>,
    account_id: String,
    service_origin: String,
) {
    if window.label() == "main" {
        submit_usage(events, account_id, service_origin, false).await;
    }
}

#[cfg(debug_assertions)]
pub(crate) fn test_record(input: Value) -> db::Result<Value> {
    let origin = input["serviceOrigin"]
        .as_str()
        .ok_or("Service origin required")?;
    let url = db::validate_url(origin)?;
    if !matches!(url.host_str(), Some("127.0.0.1" | "localhost")) {
        return Err("A loopback analytics fixture is required".into());
    }
    let account = input["accountId"].as_str().ok_or("Account ID required")?;
    let events = serde_json::from_value::<Vec<UsageEvent>>(input["events"].clone())
        .map_err(|_| "Invalid desktop usage events")?;
    let runtime = tokio::runtime::Runtime::new().map_err(|error| error.to_string())?;
    let sent = runtime.block_on(submit_usage(
        events,
        account.to_owned(),
        origin.to_owned(),
        false,
    ));
    Ok(json!({ "sent": sent }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    async fn instance_fixture(capability: Value) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let request = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim_end(), "GET /v2/instance HTTP/1.1");
            loop {
                line.clear();
                stream.read_line(&mut line).await.unwrap();
                if line.trim().is_empty() {
                    break;
                }
                assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
            }
            let body = capability.to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        });
        (origin, request)
    }

    #[test]
    fn desktop_usage_requires_the_cloud_capability_version() {
        let mut capability =
            json!({"version":1,"auth":{},"mode":"cloud","desktopUsageAnalytics":1});
        assert_eq!(
            UsageSupport::from_instance(&capability),
            UsageSupport::Standard
        );
        capability["desktopUsageEventSet"] = json!(2);
        assert_eq!(
            UsageSupport::from_instance(&capability),
            UsageSupport::Expanded
        );
        for capability in [
            json!({"version":1,"auth":{},"mode":"self-hosted","desktopUsageAnalytics":1}),
            json!({"version":1,"auth":{},"mode":"cloud","desktopUsageAnalytics":true}),
            json!({"version":1,"auth":{},"mode":"cloud","desktopUsageAnalytics":2}),
            json!({"version":1,"auth":{},"mode":"cloud"}),
            json!({"version":0,"auth":{},"mode":"cloud","desktopUsageAnalytics":1}),
            json!({"version":1,"mode":"cloud","desktopUsageAnalytics":1}),
            json!({"version":1,"auth":{},"mode":"cloud","desktopUsageEventSet":2}),
        ] {
            assert_eq!(
                UsageSupport::from_instance(&capability),
                UsageSupport::Disabled
            );
        }
    }

    #[test]
    fn desktop_usage_omits_only_expanded_signals_for_an_older_api() {
        let batch = [
            UsageEvent::Settings,
            UsageEvent::SettingsSaved,
            UsageEvent::Members,
            UsageEvent::SessionForked,
        ];
        let legacy: Vec<_> = batch
            .iter()
            .filter(|event| UsageSupport::Standard.accepts(event))
            .collect();
        assert_eq!(json!(legacy), json!(["screen:settings", "screen:members"]));
        assert!(batch
            .into_iter()
            .all(|event| UsageSupport::Expanded.accepts(&event)));
    }

    #[tokio::test]
    async fn desktop_usage_probes_are_cached_for_the_selected_service() {
        let (managed, first_request) = instance_fixture(
            json!({"version":1,"auth":{},"mode":"cloud","desktopUsageAnalytics":1}),
        )
        .await;
        let mut transport = UsageTransport::default();
        assert_eq!(transport.support(&managed).await, UsageSupport::Standard);
        first_request.await.unwrap();
        assert_eq!(transport.support(&managed).await, UsageSupport::Standard);

        let (legacy, next_request) =
            instance_fixture(json!({"version":1,"auth":{},"mode":"cloud"})).await;
        assert_eq!(transport.support(&legacy).await, UsageSupport::Disabled);
        next_request.await.unwrap();
        let until = transport.capability.as_ref().unwrap().until;
        assert_eq!(transport.support(&legacy).await, UsageSupport::Disabled);
        assert_eq!(transport.capability.as_ref().unwrap().until, until);
    }

    #[tokio::test]
    async fn desktop_usage_rejects_an_oversized_capability_response() {
        let (origin, request) = instance_fixture(json!({
            "version": 1, "auth": {}, "mode": "cloud", "desktopUsageAnalytics": 1,
            "padding": " ".repeat(CAPABILITY_LIMIT),
        }))
        .await;
        assert_eq!(probe_usage(&origin).await, None);
        request.await.unwrap();
    }

    #[test]
    fn desktop_usage_catalogue_roundtrips_mixed_versions_and_drops_private_dimensions() {
        let batch = json!([
            "screen:projects",
            "project_home_viewed",
            "resource_detail_viewed:session",
            "settings_sync_interval_changed:15:5",
            "settings_background_sync_changed:false"
        ]);
        let events: Vec<UsageEvent> = serde_json::from_value(batch.clone()).unwrap();
        let support = UsageSupport::from_instance(
            &json!({"version":1,"auth":{},"mode":"cloud","desktopUsageAnalytics":1,"desktopUsageEventSet":3}),
        );
        assert_eq!(support, UsageSupport::Catalogue);
        assert!(events.iter().all(|event| support.accepts(event)));
        assert_eq!(serde_json::to_value(events).unwrap(), batch);
        for invalid in [
            "settings_section_viewed:user@example.test",
            "settings_sync_interval_changed:5:123",
            "connector_tool_completed:get_profile",
        ] {
            assert!(serde_json::from_value::<UsageEvent>(json!(invalid)).is_err());
        }
        let tool = "connector_tool_completed:get_project_context";
        assert!(valid_signal("connector", tool));
        assert_eq!(
            serde_json::to_value(UsageEvent::Catalogue(CatalogueSignal(tool.into()))).unwrap(),
            json!(tool)
        );
    }

    #[test]
    fn onboarding_events_wait_for_a_server_that_lists_them_and_carry_fixed_words_only() {
        let instance = |set: u64| {
            UsageSupport::from_instance(
                &json!({"version":1,"auth":{},"mode":"cloud","desktopUsageAnalytics":1,"desktopUsageEventSet":set}),
            )
        };
        let events: Vec<UsageEvent> = serde_json::from_value(json!([
            "onboarding_step_shown:projects",
            "onboarding_step_completed:projects:under_30s",
            "onboarding_control_used:agents:agent_connect:claude_local",
            "onboarding_toast_shown:invite:invite_send",
            "onboarding_choice_made:project_count:several",
            "onboarding_finished:team:scanned:a"
        ]))
        .unwrap();
        assert!(events.iter().all(|event| !instance(3).accepts(event)));
        assert!(events.iter().all(|event| instance(4).accepts(event)));
        let earlier: UsageEvent = serde_json::from_value(json!("project_home_viewed")).unwrap();
        assert!(instance(3).accepts(&earlier));
        for private in [
            "onboarding_control_used:invite:invite_send:maya@acme.test",
            "onboarding_choice_made:project_count:7",
            "onboarding_step_completed:projects:42",
            "onboarding_toast_shown:sign_in:Could not reach https://orka.acme.test",
        ] {
            assert!(serde_json::from_value::<UsageEvent>(json!(private)).is_err());
        }
    }

    #[test]
    fn set_five_events_reach_only_a_service_that_lists_them() {
        let service = |set: u64| {
            UsageSupport::from_instance(
                &json!({"version":1,"auth":{},"mode":"cloud","desktopUsageAnalytics":1,"desktopUsageEventSet":set}),
            )
        };
        let batch = || {
            serde_json::from_value::<Vec<UsageEvent>>(json!([
                "session_resumed:codex:terminal",
                "session_forked:claude:iterm2",
                "conflict_resolved:memory:override",
                "plugin_install_finished:pi:remove:done",
                "sync_background_failed:server:2_3",
                "perf_sync_cycle:background:5_15s",
                "project_home_viewed"
            ]))
            .unwrap()
        };
        assert_eq!(
            json!(service(5).translate(batch())),
            json!([
                "session_resumed:codex:terminal",
                "session_forked:claude:iterm2",
                "conflict_resolved:memory:override",
                "plugin_install_finished:pi:remove:done",
                "sync_background_failed:server:2_3",
                "perf_sync_cycle:background:5_15s",
                "project_home_viewed"
            ])
        );
        for set in [3, 4] {
            assert_eq!(
                json!(service(set).translate(batch())),
                json!([
                    "session_resumed",
                    "session_forked",
                    "conflict_resolved",
                    "project_home_viewed"
                ])
            );
        }
        assert_eq!(
            json!(service(2).translate(batch())),
            json!([
                "feature:session_resumed",
                "feature:session_forked",
                "screen:projects"
            ])
        );
        assert_eq!(
            json!(UsageSupport::Standard.translate(batch())),
            json!(["feature:session_resumed", "screen:projects"])
        );
        for private in [
            "session_resumed",
            "session_resumed:codex:/Users/alice/project",
            "conflict_resolved:memory:merge",
            "conflict_resolved:instructions:keep",
            "plugin_install_finished:gemini:install:done",
            "plugin_install_finished:codex:install:Permission denied",
            "sync_background_failed:503: Memory consolidation pending:1",
            "perf_sync_cycle:background:1234",
        ] {
            assert!(serde_json::from_value::<UsageEvent>(json!(private)).is_err());
        }
    }

    #[test]
    fn desktop_usage_downgrades_bare_product_actions_for_older_event_sets() {
        for (bare, legacy) in [
            ("session_resumed", "feature:session_resumed"),
            ("session_forked", "feature:session_forked"),
            ("skill_imported", "feature:skill_imported"),
            ("memory_shared", "feature:memory_shared"),
            ("skill_shared", "feature:skill_shared"),
            ("plan_shared", "feature:plan_shared"),
            ("session_shared", "feature:session_shared"),
            ("source_connected", "feature:source_connected"),
        ] {
            let event = UsageEvent::Catalogue(CatalogueSignal(bare.to_owned()));
            let downgraded = legacy_event(event).unwrap();
            assert!(UsageSupport::Expanded.accepts(&downgraded));
            assert_eq!(serde_json::to_value(downgraded).unwrap(), json!(legacy));
        }
        let unmapped: UsageEvent = serde_json::from_value(json!("project_renamed")).unwrap();
        assert!(legacy_event(unmapped).is_none());
    }

    #[test]
    fn a_limited_signal_shares_a_batch_and_waits_only_once_it_was_delivered() {
        let (origin, hour) = ("https://api.test", Duration::from_secs(3_600));
        let retry = "sync_retry_requested";
        let batch = |account: &str| {
            let (events, hold) = native_batch(
                account,
                origin,
                &["sync_manual_completed", "screen:private"],
                Some((retry.into(), retry.into(), hour)),
            );
            (serde_json::to_value(events).unwrap(), hold)
        };
        let both = (
            json!(["sync_manual_completed", retry]),
            Some((retry.to_owned(), hour)),
        );
        assert_eq!(batch("limit-a"), both);
        assert_eq!(batch("limit-a"), both, "an undelivered batch keeps it due");

        assert!(due("limit-a", origin, retry, Some(hour)));
        assert_eq!(batch("limit-a"), (json!(["sync_manual_completed"]), None));
        assert!(!due("limit-a", origin, retry, Some(hour)));
        assert_eq!(batch("limit-b"), both, "each account has its own window");
        assert!(due("limit-a", origin, "sync_manual_failed", None));
    }

    async fn connected(listener: &tokio::net::TcpListener, wait: Duration) -> bool {
        tokio::time::timeout(wait, listener.accept()).await.is_ok()
    }

    #[tokio::test]
    async fn desktop_usage_opt_out_sends_nothing_until_the_account_opts_back_in() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("ORKA_TEST_HOME", home.path());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let account = uuid::Uuid::new_v4().to_string();
        db::profile(&account).unwrap();
        db::set(
            &db::open().unwrap(),
            "config",
            &json!({"apiUrl": origin, "mode": "cloud"}),
        )
        .unwrap();
        let db = db::open().unwrap();
        let send = || {
            submit_usage(
                vec![UsageEvent::Projects],
                account.clone(),
                origin.clone(),
                false,
            )
        };

        crate::settings::remember_opt_out(&db, true).unwrap();
        assert!(!send().await);
        native_event(&account, &origin, "project_renamed");
        connector_result(&account, &origin, "get_project_context", true);
        assert!(!connected(&listener, Duration::from_millis(200)).await);

        db::set(&db, OPT_OUT, &json!(false)).unwrap();
        assert!(opted_out(false));
        let (sent, reached) = tokio::join!(send(), connected(&listener, REQUEST_TIMEOUT));
        assert!(!sent);
        assert!(reached);
    }

    #[tokio::test]
    async fn desktop_usage_pull_never_overwrites_a_newer_settings_choice() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("ORKA_TEST_HOME", home.path());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let account = uuid::Uuid::new_v4().to_string();
        db::profile(&account).unwrap();
        db::set(
            &db::open().unwrap(),
            "config",
            &json!({"apiUrl": origin, "mode": "cloud"}),
        )
        .unwrap();
        crate::test_support::install_memory_keychain();
        crate::auth::test_session(
            &json!({"user":{"id":account},"access_token":"fixture-token",
            "refresh_token":"fixture-refresh","expires_at":i64::MAX}),
        )
        .unwrap();
        let answer = |release: tokio::sync::oneshot::Receiver<()>| {
            let listener = &listener;
            async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = vec![0; 4096];
                let read = stream.read(&mut request).await.unwrap();
                assert!(String::from_utf8_lossy(&request[..read])
                    .starts_with("GET /v2/account/preferences "));
                release.await.unwrap();
                let body = r#"{"analyticsOptOut":true}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        };

        let (release, held) = tokio::sync::oneshot::channel();
        let pull = tokio::spawn(crate::settings::pull_opt_out());
        let server = answer(held);
        let choose = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            crate::settings::remember_opt_out(&db::open().unwrap(), false).unwrap();
            release.send(()).unwrap();
        };
        tokio::join!(server, choose);
        pull.await.unwrap();
        assert_eq!(
            db::get(&db::open().unwrap(), OPT_OUT).unwrap(),
            json!(false)
        );

        let (release, held) = tokio::sync::oneshot::channel();
        release.send(()).unwrap();
        tokio::join!(answer(held), crate::settings::pull_opt_out());
        assert_eq!(db::get(&db::open().unwrap(), OPT_OUT).unwrap(), json!(true));
        assert!(opted_out(true));
    }

    #[tokio::test]
    async fn desktop_usage_pre_auth_opt_out_stops_lifecycle_events() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("ORKA_TEST_HOME", home.path());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = json!({"apiUrl": format!("http://{}", listener.local_addr().unwrap())});
        let db = db::open().unwrap();

        db::set(&db, DEVICE_OPT_OUT, &json!(true)).unwrap();
        lifecycle(&config, "auth_signin_cancelled");
        lifecycle(&config, "auth_signout_completed");
        assert!(!connected(&listener, Duration::from_millis(300)).await);

        db::set(&db, DEVICE_OPT_OUT, &json!(false)).unwrap();
        lifecycle(&config, "auth_signout_completed");
        assert!(connected(&listener, REQUEST_TIMEOUT).await);
    }

    #[test]
    fn desktop_usage_accepts_only_a_bounded_allowlist() {
        let known = json!([
            "screen:projects",
            "screen:sessions",
            "screen:memories",
            "screen:plans",
            "screen:skills",
            "screen:reviews",
            "screen:members",
            "screen:settings",
            "screen:logs",
            "feature:session_resumed",
            "feature:skill_imported",
            "feature:memory_shared",
            "feature:settings_saved",
            "feature:skill_shared",
            "feature:plan_shared",
            "feature:session_shared",
            "feature:source_connected",
            "feature:review_decided",
            "feature:session_forked"
        ]);
        let events: Vec<UsageEvent> = serde_json::from_value(known.clone()).unwrap();
        assert!(valid_batch(&events[..BATCH_LIMIT]));
        assert!(!valid_batch(&events));
        assert_eq!(serde_json::to_value(&events).unwrap(), known);
        assert!(!valid_batch(&[]));
        assert!(!valid_batch(&vec![UsageEvent::Projects; BATCH_LIMIT + 1]));
        for input in [
            json!(["screen:workspace-specific-title"]),
            json!(["feature:refresh"]),
            json!([{"screen":"projects","title":"user information"}]),
        ] {
            assert!(serde_json::from_value::<Vec<UsageEvent>>(input).is_err());
        }
    }

    /// Runs `outcome_case` in a new test process, because an agent's context
    /// call holds outcomes for the rest of its process.
    #[cfg(unix)]
    fn check_outcome(context_call: bool) {
        let module = module_path!().split_once("::").map_or("", |(_, path)| path);
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("{module}::outcome_case")])
            .args(["--ignored", "--test-threads=1"])
            .env("ORKA_OUTCOME_CONTEXT_CALL", context_call.to_string())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "context call {context_call}: {stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Runs the `context` action for a cloud account, through an agent's
    /// `--orka-context` call or as the app does, and checks that its outcome
    /// reaches the service. The service answers the usage capability probe
    /// after 200 ms, so an outcome sent in the background arrives only after
    /// the call returns, while a held one still arrives within
    /// `finish_context`'s 750 ms.
    #[cfg(unix)]
    #[test]
    #[ignore = "Runs in a fresh process started by the outcome tests"]
    fn outcome_case() {
        let Ok(context_call) = std::env::var("ORKA_OUTCOME_CONTEXT_CALL") else {
            return;
        };
        let f = crate::tests::Fixture::new();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let events = received.clone();
        std::thread::spawn(move || {
            tokio::runtime::Runtime::new().unwrap().block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                loop {
                    let (socket, _) = listener.accept().await.unwrap();
                    let mut socket = BufReader::new(socket);
                    let (route, body) = crate::test_http::read_request(&mut socket).await;
                    if route == "GET /v2/instance" {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        let capability = json!({"version":1,"auth":{},"mode":"cloud","desktopUsageAnalytics":1,"desktopUsageEventSet":3});
                        crate::test_http::respond(socket, 200, &capability).await;
                    } else {
                        events.lock().unwrap().push((route, body));
                        crate::test_http::respond(socket, 204, &Value::Null).await;
                    }
                }
            })
        });
        db::set(&f.db, "config", &json!({ "apiUrl": origin })).unwrap();
        crate::test_support::install_memory_keychain();
        let account = db::get(&f.db, "user").unwrap();
        crate::auth::test_session(
            &json!({"user":{"id":account},"access_token":"agent","refresh_token":"unused"}),
        )
        .unwrap();
        let project = f.project["id"].as_str().unwrap();
        db::upsert(&db::open().unwrap(), "projects", project, "", &f.project).unwrap();
        let input = json!({ "projectId": project });
        let sent = [(
            "POST /v2/analytics/desktop".to_owned(),
            json!({"events":["context_retrieved"]}),
        )];
        if context_call == "true" {
            crate::context_call(&json!({"action":"context","input":input}).to_string()).unwrap();
        } else {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(crate::governance::governance_command(
                    "context".into(),
                    input,
                ))
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while received.lock().unwrap().is_empty() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        assert_eq!(*received.lock().unwrap(), sent);
    }

    /// An agent's context call exits as soon as it prints its result, so it
    /// sends the outcome before it returns.
    #[cfg(unix)]
    #[test]
    fn desktop_usage_sends_an_agent_context_calls_outcome_before_it_returns() {
        check_outcome(true);
    }

    /// The app, hooks and the plugin send outcomes in the background, as they
    /// happen.
    #[cfg(unix)]
    #[test]
    fn desktop_usage_sends_other_outcomes_in_the_background() {
        check_outcome(false);
    }
}
