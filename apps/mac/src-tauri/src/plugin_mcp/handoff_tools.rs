use super::{output_schema, remote_tool, tool_annotations};
use crate::{db::Result, plugin_connection, sync};
use serde_json::{json, Value};

pub(super) const LIST: &str = "list_handoffs";
pub(super) const CREATE: &str = "create_handoff";

pub(super) fn definitions() -> [Value; 2] {
    let string = json!({"type":"string"});
    let uuid = json!({"type":"string","format":"uuid"});
    let boolean = json!({"type":"boolean"});
    let tool = json!({"type":"object","additionalProperties":false,
        "properties":{"name":string,"input":string,"output":string,"isError":boolean,"truncated":boolean},
        "required":["name","input","output","isError","truncated"]});
    let turn = json!({"type":"object","additionalProperties":false,
        "properties":{"role":{"type":"string","enum":["user","assistant"]},"text":string,"tools":{"type":"array","items":tool}},
        "required":["role","text"]});
    let memory = json!({"type":"object","additionalProperties":false,
        "properties":{"slug":string,"title":string,"scope":{"type":"string","enum":["local","shared"]},"content":string},
        "required":["slug","title","scope","content"]});
    let file = json!({"type":"object","additionalProperties":false,
        "properties":{"path":string,"content":string},"required":["path","content"]});
    let skill = json!({"type":"object","additionalProperties":false,
        "properties":{"slug":{"type":"string","maxLength":80},"title":{"type":"string","maxLength":240},
            "files":{"type":"array","minItems":1,"maxItems":200,"items":file}},"required":["slug","title","files"]});
    let definition = |name, description, properties, required| {
        let annotations = tool_annotations(name);
        json!({"name":name,"title":annotations["title"],"annotations":annotations,"description":description,
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})
    };
    [
        definition(
            LIST,
            "List active browser handoff metadata, newest first. Includes your own handoffs and handoffs shared with a project you can access. Pass nextCursor unchanged as cursor for the next page. Listed links require sign-in as the creator or a current project member. Unlisted bearer links are only returned on creation.",
            json!({"limit":{"type":"integer","minimum":1,"maximum":50},"cursor":string}),
            Vec::<&str>::new(),
        ),
        definition(
            CREATE,
            "Publish a browser handoff only when the user explicitly requests publication and chooses the audience. Supply the reviewed, redacted snapshot as turns and any explicitly selected memories or skills. Orka does not fetch content for you. Set projectId for a members-only project link. Omit projectId only when the user wants an unlisted link anyone can open. Supply a fresh request UUID and reuse it only for the same submission after an unconfirmed outcome. An unlisted retry replaces the previous link.",
            json!({
                "requestId":uuid,"projectId":uuid,"title":{"type":"string","minLength":1,"maxLength":240},
                "source":{"type":"string","enum":["claude","codex","pi","opencode","antigravity"]},
                "handoffNote":{"type":"string","maxLength":500},"includeToolCalls":boolean,
                "turns":{"type":"array","minItems":1,"items":turn},"memories":{"type":"array","maxItems":50,"items":memory},
                "skills":{"type":"array","maxItems":50,"items":skill}
            }),
            vec!["requestId", "title", "source", "includeToolCalls", "turns", "memories"],
        ),
    ]
}

pub(super) fn scope(name: &str) -> Option<&'static str> {
    match name {
        LIST => Some(plugin_connection::HANDOFF_READ_SCOPE),
        CREATE => Some(plugin_connection::HANDOFF_CREATE_SCOPE),
        _ => None,
    }
}

pub(super) async fn run(
    binding: &plugin_connection::Binding,
    name: &str,
    args: &Value,
) -> Result<Value> {
    binding.check_current()?;
    let instance = sync::api_at(
        &binding.account_id,
        &binding.service_origin,
        "GET",
        "/v2/instance",
        None,
    )
    .await?;
    binding.check_current()?;
    if instance["desktopConnector"] != 1 || instance["browserHandoffProjects"] != 1 {
        return Err("Browser handoff tools require an updated Orka Cloud service.".into());
    }
    let result = remote_tool(binding, name, args).await?;
    let content = &result["structuredContent"];
    output_schema::check(name, content)?;
    let origin = crate::handoffs::browser_origin(&instance)?;
    if name == CREATE {
        check_link(content, &origin, args["projectId"].is_string())?;
    } else if let Some(items) = content["items"].as_array() {
        for item in items {
            check_link(item, &origin, true)?;
        }
    }
    Ok(result)
}

fn check_link(item: &Value, origin: &reqwest::Url, authenticated: bool) -> Result<()> {
    let invalid = "The Orka service returned an unexpected handoff link.";
    let id = item["id"].as_str().ok_or(invalid)?;
    let url = item["url"].as_str().ok_or(invalid)?;
    crate::handoffs::checked_link(url, origin, authenticated.then_some(id)).map(|_| ())
}
