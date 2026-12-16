use crate::db::Result;
use serde_json::Value;

pub(crate) const UNAVAILABLE: &str =
    "The Thencee desktop connector is unavailable on this platform.";
pub(crate) const FULL: &str = "Thencee is busy with other assistant requests. Try again shortly.";

pub(crate) fn exchange(_request: &Value) -> Result<Value> {
    Err(UNAVAILABLE.into())
}
