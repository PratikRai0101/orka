use keyring::credential::{Credential, CredentialApi, CredentialBuilderApi, CredentialPersistence};
#[cfg(debug_assertions)]
use serde_json::{json, Value};
#[cfg(debug_assertions)]
use std::io::{BufRead, Write};
use std::{
    any::Any,
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

type Secrets = Arc<Mutex<BTreeMap<String, Zeroizing<Vec<u8>>>>>;
struct Builder(Secrets);
struct MemoryCredential {
    name: String,
    secrets: Secrets,
}
impl CredentialBuilderApi for Builder {
    fn build(
        &self,
        _: Option<&str>,
        service: &str,
        user: &str,
    ) -> keyring::Result<Box<Credential>> {
        Ok(Box::new(MemoryCredential {
            name: format!("{service}:{user}"),
            secrets: self.0.clone(),
        }))
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn persistence(&self) -> CredentialPersistence {
        CredentialPersistence::ProcessOnly
    }
}
impl CredentialApi for MemoryCredential {
    fn set_secret(&self, value: &[u8]) -> keyring::Result<()> {
        self.secrets
            .lock()
            .unwrap()
            .insert(self.name.clone(), Zeroizing::new(value.to_vec()));
        Ok(())
    }
    fn get_secret(&self) -> keyring::Result<Vec<u8>> {
        self.secrets
            .lock()
            .unwrap()
            .get(&self.name)
            .map(|v| v.to_vec())
            .ok_or(keyring::Error::NoEntry)
    }
    fn delete_credential(&self) -> keyring::Result<()> {
        self.secrets
            .lock()
            .unwrap()
            .remove(&self.name)
            .map(|_| ())
            .ok_or(keyring::Error::NoEntry)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}
pub(crate) fn install_memory_keychain() {
    keyring::set_default_credential_builder(Box::new(Builder(Arc::new(Mutex::new(
        BTreeMap::new(),
    )))));
}

#[cfg(debug_assertions)]
fn field<'a>(value: &'a Value, name: &str) -> crate::db::Result<&'a str> {
    value[name]
        .as_str()
        .ok_or_else(|| format!("Missing {name}"))
}

#[cfg(debug_assertions)]
pub fn run() {
    if std::env::var_os("ORKA_TEST_HOME").is_none() {
        eprintln!("Isolated test home required");
        std::process::exit(1);
    }
    install_memory_keychain();
    let runtime = tokio::runtime::Runtime::new().expect("Test runtime");
    #[cfg(unix)]
    let mut connector_broker: Option<crate::plugin_broker::Broker> = None;
    for line in std::io::stdin().lock().lines() {
        let result = (|| -> crate::db::Result<Value> {
            let input: Value = serde_json::from_str(&line.map_err(|_| "Test input unavailable")?)
                .map_err(|_| "Invalid test input")?;
            match input["action"].as_str().unwrap_or("") {
                "cloud" => runtime.block_on(crate::commands::run_cloud_action(
                    field(&input, "operation")?.into(),
                    input["input"].clone(),
                    None,
                )),
                "project" => runtime.block_on(crate::projects::project_command(
                    input["operation"]
                        .as_str()
                        .ok_or("Missing project action")?
                        .into(),
                    input["input"].clone(),
                )),
                "settings" => runtime.block_on(crate::settings::settings_command(
                    field(&input, "operation")?.into(),
                    input["context"].clone(),
                    input.get("input").cloned(),
                )),
                "onboarding" => runtime.block_on(crate::onboarding::onboarding_command(
                    field(&input, "operation")?.into(),
                    input["input"].clone(),
                    input.get("context").cloned(),
                )),
                "disconnect-source" => runtime
                    .block_on(crate::sources::disconnect_project_source(
                        field(&input, "projectId")?.into(),
                        field(&input, "sourceId")?.into(),
                    ))
                    .map(|_| json!({})),
                "start-source-sync" => crate::sources::start_source_sync(
                    field(&input, "projectId")?.into(),
                    field(&input, "sourceId")?.into(),
                )
                .map(|_| json!({})),
                "switch-service" => runtime
                    .block_on(crate::commands::switch_service(input["config"].clone()))
                    .map(|_| json!({})),
                "setup" => {
                    crate::auth::sign_out()?;
                    runtime.block_on(crate::commands::configure(
                        json!({"apiUrl":input["url"],"syncMinutes":15}),
                    ))?;
                    let session = if input["session"].is_object() {
                        input["session"].clone()
                    } else {
                        json!({"user":{"id":input["user"]},"access_token":input["user"],"refresh_token":"unused-test-refresh","expires_at":chrono::Utc::now().timestamp()+86400})
                    };
                    if session["user"]["id"] != input["user"] {
                        return Err("Test session belongs to another account".into());
                    }
                    crate::auth::test_session(&session)?;
                    let db = crate::db::open()?;
                    let id = field(&input, "projectId")?;
                    let mut project = json!({"id":id,"name":"Orka native test","path":input["path"],"role":"member"});
                    if let Some(sources) = input["sources"].as_array() {
                        let mut sources = sources.clone();
                        for source in &mut sources {
                            if let Some(path) = source["path"].as_str() {
                                let root = std::path::Path::new(path)
                                    .canonicalize()
                                    .map_err(|error| error.to_string())?;
                                source["folderIdentity"] =
                                    json!(crate::indexer::folder_identity(&root)?);
                                source["path"] = json!(root);
                            }
                        }
                        project["sources"] = json!(sources);
                        project.as_object_mut().unwrap().remove("path");
                    }
                    crate::db::upsert(&db, "projects", id, id, &project)?;
                    Ok(json!({}))
                }
                "repository" => runtime.block_on(crate::repositories::repository_command(
                    field(&input, "operation")?.into(),
                    input["input"].clone(),
                    serde_json::from_value(input["context"].clone())
                        .map_err(|error| error.to_string())?,
                )),
                "plugin" => runtime.block_on(crate::plugin_mcp::call(
                    field(&input, "tool")?,
                    &input["input"],
                )),
                "plugin-authorization" => {
                    runtime.block_on(crate::plugin_connection::plugin_authorization(
                        field(&input, "operation")?.into(),
                        input["input"].clone(),
                    ))
                }
                "plugin-status" => crate::plugin_connection::plugin_connection_status(),
                "plugin-requests" => crate::plugin_connection::plugin_connection_requests(),
                #[cfg(unix)]
                "plugin-start" => {
                    connector_broker = Some(crate::plugin_broker::start()?);
                    Ok(json!({"directory":crate::plugin_broker::directory()?}))
                }
                #[cfg(unix)]
                "plugin-stop" => {
                    connector_broker.take();
                    Ok(json!({}))
                }
                #[cfg(unix)]
                "antigravity-plugin" => {
                    crate::plugin_update::test_antigravity(field(&input, "operation")?)
                }
                "plugin-refresh" => crate::auth::test_session(&input["session"]).map(|_| json!({})),
                "plugin-sign-out" => runtime
                    .block_on(crate::commands::sign_out(None))
                    .map(|_| json!({})),
                "governance" => runtime.block_on(crate::governance::governance_command(
                    input["operation"]
                        .as_str()
                        .ok_or("Missing operation")?
                        .into(),
                    input["input"].clone(),
                )),
                "handoff-candidates" => crate::handoffs::candidates_command(
                    field(&input, "sessionId")?,
                    serde_json::from_value::<Option<crate::handoffs::HandoffSessionSelection>>(
                        input["sessionSnapshot"].clone(),
                    )
                    .map_err(|e| e.to_string())?
                    .as_ref(),
                    input["accountId"].as_str().map(str::to_owned),
                    input["serviceOrigin"].as_str().map(str::to_owned),
                    input["includeSkills"] == true,
                ),
                "create-handoff" => {
                    runtime.block_on(crate::handoffs::create(input["input"].clone()))
                }
                "list-handoffs" => runtime.block_on(crate::handoffs::list_with(
                    input["accountId"].as_str().map(str::to_owned),
                    input["serviceOrigin"].as_str().map(str::to_owned),
                )),
                "revoke-handoff" => runtime.block_on(crate::handoffs::revoke_with(
                    field(&input, "id")?.into(),
                    input["accountId"].as_str().map(str::to_owned),
                    input["serviceOrigin"].as_str().map(str::to_owned),
                )),
                "snapshot" => crate::commands::snapshot(),
                "connect-sources" => runtime
                    .block_on(crate::sources::connect_project_sources(
                        field(&input, "projectId")?.into(),
                        input["paths"]
                            .as_array()
                            .ok_or("Choose folders")?
                            .iter()
                            .map(|path| {
                                path.as_str()
                                    .map(str::to_owned)
                                    .ok_or_else(|| "Invalid folder".into())
                            })
                            .collect::<crate::db::Result<Vec<_>>>()?,
                        input["sourceId"].as_str().map(str::to_owned),
                    ))
                    .map(|_| json!({})),
                "global-scan" => {
                    let db = crate::db::open()?;
                    let project = crate::governance::project(&db, field(&input, "projectId")?)?;
                    let project = crate::sources::select(&project, input["sourceId"].as_str())?;
                    serde_json::to_value(crate::global_skills::scan(&db, &project)?)
                        .map_err(|error| error.to_string())
                }
                "global-add" => {
                    let _lock = crate::projects::lock()?;
                    let db = crate::db::open()?;
                    let project = crate::governance::project(&db, field(&input, "projectId")?)?;
                    let project = crate::sources::select(&project, input["sourceId"].as_str())?;
                    crate::global_skills::add(&db, &project, field(&input, "skillId")?)
                }
                "global-add-many" => {
                    let ids = input["skillIds"]
                        .as_array()
                        .ok_or("Missing skills")?
                        .iter()
                        .map(|id| {
                            id.as_str()
                                .map(str::to_string)
                                .ok_or_else(|| "Invalid skill".to_string())
                        })
                        .collect::<crate::db::Result<Vec<_>>>()?;
                    crate::global_skills::add_many_when_ready(
                        field(&input, "projectId")?,
                        &ids,
                        input["sourceId"].as_str(),
                        std::time::Duration::from_secs(5),
                    )
                }
                "codex-skills" => crate::native::Rpc::connect()?.call(
                    "skills/list",
                    json!({"cwds":[field(&input, "path")?],"forceReload":false}),
                ),
                "session-action" => crate::commands::session_action(
                    field(&input, "id")?.into(),
                    field(&input, "operation")?.into(),
                    None,
                    None,
                )
                .map(|_| json!({})),
                "sync" => runtime.block_on(crate::sync::once()).map(|_| json!({})),
                "logout" => crate::auth::sign_out().map(|_| json!({})),
                _ => Err("Unknown test operation".into()),
            }
        })();
        println!(
            "{}",
            match result {
                Ok(value) => json!({"value":value}),
                Err(error) => json!({"error":error}),
            }
        );
        std::io::stdout().flush().expect("Test output");
    }
}
