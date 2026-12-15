use super::{current_checkout, pull, Output};
use crate::error::Result;
use crate::hooks::{self, Provider};
use serde_json::json;

pub fn hook(install: bool, provider: Provider) -> Result<Output> {
    let root = current_checkout()?;
    let changed = if install {
        crate::desktop::refuse_writes()?;
        hooks::install(&root, &pull::need_link(&root)?, provider)?
    } else {
        hooks::remove(&root, provider)?
    };
    let status = match (install, changed) {
        (true, true) => "installed",
        (true, false) => "already installed",
        (false, true) => "removed",
        (false, false) => "already removed",
    };
    let next = if install && changed {
        "Run thencee pull or sync to refresh the hook's local context.\n"
    } else {
        ""
    };
    Ok(Output::new(
        format!("{} prompt hook {status}.\n{next}", provider.name()),
        json!({"provider": provider.name(), "installed": install, "changed": changed}),
    ))
}
