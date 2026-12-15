//! A blocking client for the service's `/v2` routes, shaped like the desktop
//! app's `sync::request_with`: a 30-second timeout, no redirects and the
//! governance header on every request.

use crate::credentials::Secret;
use crate::error::{Error, Result};
use reqwest::{
    blocking::{Client, Response},
    header::{ACCEPT, CONTENT_TYPE},
    Method,
};
use serde_json::Value;
use std::{collections::HashMap, io::Read, time::Duration};

const USER_AGENT: &str = concat!("thencee/", env!("CARGO_PKG_VERSION"));

/// The largest file the service accepts in its blob upload route.
pub const MAX_BLOB: u64 = 128 * 1024 * 1024;

/// The most of a JSON answer thencee reads. The largest, a page of the
/// project feed, holds at most 200 items.
const MAX_JSON: u64 = 64 * 1024 * 1024;

pub struct Api {
    client: Client,
    pub server: String,
    token: Option<Secret>,
}

/// A service answer before any error mapping.
pub struct Reply {
    pub status: u16,
    pub body: Value,
    pub content_type: String,
}

/// A file as a download route sends it, before any error mapping.
pub struct Download {
    pub status: u16,
    pub content_type: String,
    pub disposition: String,
    pub bytes: Vec<u8>,
}

/// Whether a failed request could have reached the service.
#[derive(Debug, PartialEq, Eq)]
pub enum Delivery {
    /// The request never left this machine.
    Unsent,
    /// The request may have arrived, but no answer was read.
    Unconfirmed,
}

impl Api {
    pub fn new(server: &str, token: Option<&Secret>) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(USER_AGENT)
            .build()
            .map_err(|error| Error::failed(format!("Can't start the HTTP client: {error}")))?;
        Ok(Self {
            client,
            server: server.trim_end_matches('/').to_owned(),
            token: token.cloned(),
        })
    }

    fn request(&self, method: Method, path: &str) -> reqwest::blocking::RequestBuilder {
        let request = self
            .client
            .request(method, format!("{}{path}", self.server))
            .header("X-Orka-Governance", "1");
        match &self.token {
            Some(token) => request.bearer_auth(token.expose()),
            None => request,
        }
    }

    /// Sends a request and returns the status and JSON body, or why it failed.
    pub fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> std::result::Result<Reply, (Delivery, Error)> {
        self.send_accept(method, path, body, None)
    }

    pub fn send_accept(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        accept: Option<&str>,
    ) -> std::result::Result<Reply, (Delivery, Error)> {
        let mut request = self.request(method, path);
        if let Some(body) = body {
            request = request.json(body);
        }
        if let Some(accept) = accept {
            request = request.header(ACCEPT, accept);
        }
        let response = request.send().map_err(|error| {
            let delivery = if error.is_connect() {
                Delivery::Unsent
            } else {
                Delivery::Unconfirmed
            };
            (delivery, self.unreachable())
        })?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = self
            .body(response)
            .map_err(|error| (Delivery::Unconfirmed, error))?;
        let mut body: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        if !(200..300).contains(&status) {
            if let (Some(token), Some(error)) = (&self.token, body.get_mut("error")) {
                if let Some(message) = error.as_str() {
                    *error = Value::String(message.replace(token.expose(), "[REDACTED]"));
                }
            }
        }
        Ok(Reply {
            status,
            body,
            content_type,
        })
    }

    /// An answer's body, reading no more than a JSON answer may hold.
    fn body(&self, response: Response) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        response
            .take(MAX_JSON + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| self.unreachable())?;
        if bytes.len() as u64 > MAX_JSON {
            return Err(Error::failed(format!(
                "{} answered with more than 64 MiB, so thencee stopped reading.",
                self.server
            )));
        }
        Ok(bytes)
    }

    fn unreachable(&self) -> Error {
        Error::failed(format!(
            "Can't reach {}. Check your connection and try again.",
            self.server
        ))
    }

    /// Sends a request and maps any failure to a plain message.
    pub fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value> {
        let reply = self.send(method, path, body).map_err(|(_, error)| error)?;
        if (200..300).contains(&reply.status) {
            Ok(reply.body)
        } else {
            Err(failure(reply.status, &reply.body))
        }
    }

    pub fn get(&self, path: &str) -> Result<Value> {
        self.call(Method::GET, path, None)
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.call(Method::POST, path, Some(body))
    }

    /// GETs a file as it is, such as a browser handoff's prompt from the
    /// Dashboard, reading no more than a JSON answer may hold.
    pub fn download(&self, path: &str) -> Result<Download> {
        let response = self
            .request(Method::GET, path)
            .send()
            .map_err(|_| self.unreachable())?;
        let header = |name: reqwest::header::HeaderName| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned()
        };
        let content_type = header(reqwest::header::CONTENT_TYPE);
        let disposition = header(reqwest::header::CONTENT_DISPOSITION);
        let status = response.status().as_u16();
        Ok(Download {
            status,
            content_type,
            disposition,
            bytes: self.body(response)?,
        })
    }

    /// Mirrors `sync::fetched_blob`: the bytes must match the size and hash.
    /// It reads at most one byte past `size`, so a wrong answer can't fill
    /// memory. The inner error says why this one file can't be used; the
    /// outer one stops the pull, when the service is unreachable or the
    /// sign-in has ended.
    pub fn blob(
        &self,
        project: &str,
        hash: &str,
        size: u64,
    ) -> Result<std::result::Result<Vec<u8>, String>> {
        if size > MAX_BLOB {
            return Ok(Err("It is larger than the service allows".into()));
        }
        let response = self
            .request(Method::GET, &format!("/v2/blobs/{project}/{hash}"))
            .send()
            .map_err(|_| self.unreachable())?;
        let status = response.status().as_u16();
        if !response.status().is_success() {
            let error = refused(status, response);
            return match error.kind {
                crate::error::Kind::SignIn => Err(error),
                _ => Ok(Err(error.message)),
            };
        }
        self.verified_blob(response, hash, size)
    }

    /// Requests short-lived links only on a server that advertises them. A
    /// previous server or a refused batch can still serve authenticated GETs.
    pub fn blob_links(
        &self,
        project: &str,
        hashes: &[&str],
        supported: bool,
    ) -> HashMap<String, String> {
        let mut links = HashMap::new();
        if !supported {
            return links;
        }
        for chunk in hashes.chunks(200) {
            if let Ok(reply) = self.post(
                "/v2/blobs/links",
                &serde_json::json!({"projectId":project,"hashes":chunk}),
            ) {
                for link in reply["links"].as_array().into_iter().flatten() {
                    if let (Some(hash), Some(url)) = (link["hash"].as_str(), link["url"].as_str()) {
                        if chunk.contains(&hash) {
                            links.insert(hash.to_owned(), url.to_owned());
                        }
                    }
                }
            }
        }
        links
    }

    /// These requests carry no bearer and never follow redirects. Only the
    /// current service's exact signed-file endpoint may receive the query.
    pub fn signed_blob(&self, url: &str, project: &str, hash: &str, size: u64) -> Option<Vec<u8>> {
        if size > MAX_BLOB {
            return None;
        }
        let url = reqwest::Url::parse(url).ok()?;
        let expected =
            reqwest::Url::parse(&format!("{}/v2/blobs/signed/{project}/{hash}", self.server))
                .ok()?;
        if url.origin() != expected.origin()
            || url.path() != expected.path()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.query().is_none()
        {
            return None;
        }
        let response = self.client.get(url).send().ok()?;
        if !response.status().is_success() {
            return None;
        }
        self.verified_blob(response, hash, size).ok()?.ok()
    }

    fn verified_blob(
        &self,
        response: Response,
        hash: &str,
        size: u64,
    ) -> Result<std::result::Result<Vec<u8>, String>> {
        let mut bytes = Vec::new();
        response
            .take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| self.unreachable())?;
        if !orka_sync::blob_matches(&bytes, hash, size) {
            return Ok(Err(orka_sync::BLOB_VERIFICATION_ERROR.into()));
        }
        Ok(Ok(bytes))
    }

    /// Mirrors `sync::upload` for one file.
    pub fn put_blob(&self, project: &str, hash: &str, bytes: Vec<u8>) -> Result<()> {
        let response = self
            .request(Method::PUT, &format!("/v2/blobs/{project}/{hash}"))
            .body(bytes)
            .send()
            .map_err(|_| self.unreachable())?;
        if response.status().is_success() {
            return Ok(());
        }
        Err(refused(response.status().as_u16(), response))
    }
}

/// The error a refusal explains, read from at most the first 64 KiB of the
/// answer, so a wrong answer can't fill memory.
fn refused(status: u16, answer: impl Read) -> Error {
    let mut text = Vec::new();
    let _ = answer.take(64 * 1024).read_to_end(&mut text);
    failure(status, &serde_json::from_slice(&text).unwrap_or_default())
}

pub const READ_ONLY: &str = "This thencee sign-in is read-only. To save changes, reconnect Hosted MCP with \"Save changes from the thencee CLI\" turned on, ask your assistant for a new ticket, and run `thencee login --ticket <ticket>` again.";

/// What to do about a sign-in the service no longer accepts, after the
/// service's own words. Revoking a Hosted MCP connection signs out its
/// sign-ins, and a new ticket needs the connection back.
pub fn sign_in_again(said: &str) -> String {
    let said = match said {
        "" => "Your thencee sign-in expired or was revoked.".to_owned(),
        // Older services leave out the period.
        said if !said.ends_with(['.', '!', '?']) => format!("{said}."),
        said => said.to_owned(),
    };
    format!("{said} If its Hosted MCP connection was revoked, reconnect Hosted MCP first. Then ask your assistant for a new ticket and run `thencee login --ticket <ticket>`.")
}

/// The service's own words for an error, if it gave any.
pub fn server_text(body: &Value) -> String {
    body["error"].as_str().unwrap_or_default().trim().to_owned()
}

/// Turns an error answer into a message, with the sign-in errors from the
/// CLI contract spelled out.
pub fn failure(status: u16, body: &Value) -> Error {
    let code = body["code"].as_str().unwrap_or_default();
    let message = server_text(body);
    let message = message.as_str();
    match (status, code) {
        (401, _) => Error::sign_in(sign_in_again(message)),
        (403, "cli_route_unavailable") => {
            Error::failed("This server doesn't let the thencee CLI do that.")
        }
        // `not_granted` covers a read-only sign-in, a project or kind outside
        // the grant and Only me items; the service's text says which.
        (403, "not_granted") if message.contains("read-only") => Error::failed(READ_ONLY),
        (403, _) if !message.is_empty() => Error::failed(message),
        (403, _) => Error::failed("The server doesn't let this sign-in do that."),
        (300..=399, _) => Error::failed(format!(
            "The server answered with a redirect (HTTP {status}). Check the server address."
        )),
        _ if !message.is_empty() => Error::failed(format!("{message} (HTTP {status})")),
        _ => Error::failed(format!("The server refused the request (HTTP {status}).")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Kind;
    use serde_json::json;

    #[test]
    fn errors_map_to_plain_messages() {
        let contract: Value =
            serde_json::from_str(include_str!("../tests/fixtures/cli-login.json")).unwrap();
        let refusal = |name: &str| {
            let error = &contract["errors"][name];
            failure(error["status"].as_u64().unwrap() as u16, &error["body"]).message
        };
        let expired = &contract["errors"]["credentialInvalid"]["body"];
        assert_eq!(failure(401, expired).kind, Kind::SignIn);
        assert_eq!(
            refusal("credentialInvalid"),
            "This thencee sign-in expired or was revoked. Sign in again with a new ticket. If its Hosted MCP connection was revoked, reconnect Hosted MCP first. Then ask your assistant for a new ticket and run `thencee login --ticket <ticket>`."
        );
        assert!(failure(401, &Value::Null)
            .message
            .starts_with("Your thencee sign-in expired or was revoked. If its Hosted MCP"));
        // Older services say it without a period.
        assert!(failure(401, &json!({"error":"Sign in required"}))
            .message
            .starts_with("Sign in required. If its Hosted MCP"));
        assert_eq!(
            refusal("cliLoginUnavailable"),
            "This server has turned off thencee sign-in."
        );
        assert_eq!(
            failure(403, &contract["errors"]["cliLoginUnavailable"]["body"]).kind,
            Kind::Failed
        );
        assert_eq!(refusal("readOnly"), READ_ONLY);
        assert_eq!(refusal("projectNotGranted"), "Project access denied");
        assert_eq!(
            refusal("kindNotGranted"),
            "This thencee sign-in can't save this kind of item."
        );
        assert_eq!(
            failure(403, &json!({"error":"Resource access denied"})).message,
            "Resource access denied"
        );
        assert!(failure(403, &json!({"code":"cli_route_unavailable"}))
            .message
            .contains("doesn't let"));
        assert_eq!(
            failure(409, &json!({"error":"Project archived"})).message,
            "Project archived (HTTP 409)"
        );
        assert_eq!(failure(500, &Value::Null).kind, Kind::Failed);
    }
}
