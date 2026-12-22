//! The base of every Microsoft Graph call (RNF06, Arq 5.2, 5.4, 15 T4).
//!
//! Every request asks for immutable IDs, so a message keeps its ID when it
//! moves between folders. Throttling (429) and unavailability (503) are
//! retried with growing waits up to a limit, and `$batch` sends up to 20
//! requests per call with each answer handled on its own.

mod batch;
mod error;
mod retry;

use std::time::Duration;

use crate::auth::AccessToken;
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE, RETRY_AFTER};
use reqwest::{Method, StatusCode};
use serde_json::Value;
use url::Url;

pub use error::GraphError;
pub use retry::RetryPolicy;

/// The `Prefer` value that every call carries, inside `$batch` too.
pub const IMMUTABLE_ID: &str = r#"IdType="ImmutableId""#;

const GRAPH_V1: &str = "https://graph.microsoft.com/v1.0/";

/// One call to Graph, with a path relative to the API version, such as
/// `me/mailFolders`.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphRequest {
    /// The HTTP method.
    pub method: Method,
    /// Path and query, relative to the API version.
    pub path: String,
    /// JSON body, when the call has one.
    pub body: Option<Value>,
}

impl GraphRequest {
    /// A `GET` without a body.
    pub fn get(path: impl Into<String>) -> Self {
        Self {
            method: Method::GET,
            path: path.into(),
            body: None,
        }
    }

    /// Whether the call only reads, so a dropped one is safe to send again:
    /// a `GET`, or a `$batch` made only of `GET`s.
    pub fn is_read_only(&self) -> bool {
        if self.method == Method::GET {
            return true;
        }
        self.method == Method::POST
            && self.path == "$batch"
            && self.body.as_ref().is_some_and(|body| {
                body["requests"]
                    .as_array()
                    .is_some_and(|calls| calls.iter().all(|call| call["method"] == "GET"))
            })
    }

    /// A call with a JSON body, such as a `POST` or a `PATCH`.
    pub fn with_body(method: Method, path: impl Into<String>, body: Value) -> Self {
        Self {
            method,
            path: path.into(),
            body: Some(body),
        }
    }
}

/// Sends calls to Graph with the immutable ID header and the retry rules.
#[derive(Clone, Debug)]
pub struct GraphClient {
    http: reqwest::Client,
    base: Url,
    retry: RetryPolicy,
}

impl Default for GraphClient {
    fn default() -> Self {
        Self::with_base(Url::parse(GRAPH_V1).expect("constant URL is valid"))
    }
}

impl GraphClient {
    /// A client for another address, such as a fake server in tests. The
    /// address must end with `/`.
    pub fn with_base(base: Url) -> Self {
        Self {
            http: http_client(Duration::from_secs(120)),
            base,
            retry: RetryPolicy::default(),
        }
    }

    /// Replaces how long one try may take before it counts as a dropped
    /// connection.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.http = http_client(timeout);
        self
    }

    /// Replaces the retry rules.
    #[must_use]
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Sends one call, retrying 429, 503 and 504 as the retry rules allow,
    /// and gives back the JSON answer (`null` when the answer has no body).
    ///
    /// A read that times out or cannot connect is retried by the same rules.
    /// A write is not: it may have reached Graph, so it goes back to the
    /// caller, whose operation queue checks before repeating it (Arq 5.4).
    pub async fn send(
        &self,
        token: &AccessToken,
        request: &GraphRequest,
    ) -> Result<Value, GraphError> {
        let mut attempt = 1;
        loop {
            let answer = match self.call(token, request).await {
                Ok(answer) => answer,
                Err(GraphError::Network(error))
                    if request.is_read_only() && (error.is_timeout() || error.is_connect()) =>
                {
                    let Some(wait) = self.retry.wait(attempt, None) else {
                        return Err(GraphError::Network(error));
                    };
                    tracing::warn!(
                        attempt,
                        wait_ms = wait.as_millis(),
                        "graph read dropped, trying again"
                    );
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
            if !answer.must_wait() {
                return answer.into_result();
            }
            match self.retry.wait(attempt, answer.retry_after) {
                Some(wait) => {
                    tracing::warn!(
                        status = answer.status.as_u16(),
                        attempt,
                        wait_ms = wait.as_millis(),
                        "graph asked to wait"
                    );
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                }
                None => return Err(answer.gave_up(attempt)),
            }
        }
    }

    async fn call(
        &self,
        token: &AccessToken,
        request: &GraphRequest,
    ) -> Result<Answer, GraphError> {
        let url = self.url(&request.path)?;
        let mut builder = self
            .http
            .request(request.method.clone(), url)
            .bearer_auth(token.secret())
            .header("Prefer", IMMUTABLE_ID);
        if let Some(body) = &request.body {
            builder = builder
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_string());
        } else if request.method != Method::GET {
            // A POST with no body, such as `permanentDelete`, still says its
            // length: Graph's front end refuses it otherwise (411).
            builder = builder.header(CONTENT_LENGTH, "0");
        }
        let response = builder
            .send()
            .await
            .map_err(|error| GraphError::Network(error.without_url()))?;
        let status = response.status();
        let retry_after = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(parse_retry_after);
        let content_type = content_type(response.headers().get(CONTENT_TYPE));
        let bytes = response
            .bytes()
            .await
            .map_err(|error| GraphError::Network(error.without_url()))?;
        let body = match serde_json::from_slice(&bytes) {
            _ if bytes.is_empty() => Value::Null,
            Ok(body) => body,
            // An error status is handled by its code, whatever the body is.
            Err(_) if !status.is_success() => Value::Null,
            Err(_) => {
                return Err(GraphError::BadAnswer(format!(
                    "status {}, content-type {content_type}, the answer is not JSON",
                    status.as_u16()
                )));
            }
        };
        Ok(Answer {
            status,
            retry_after,
            body,
        })
    }

    /// The path, relative to the base, of a full link that Graph sent, such
    /// as a delta `@odata.nextLink`. A link to anywhere else is refused.
    pub fn relative(&self, link: &str) -> Result<String, GraphError> {
        let path = link
            .strip_prefix(self.base.as_str())
            .ok_or(GraphError::InvalidPath)?;
        self.url(path)?;
        Ok(path.to_owned())
    }

    /// Joins `path` to the base, refusing anything that would send the token
    /// somewhere else.
    fn url(&self, path: &str) -> Result<Url, GraphError> {
        let url = self.base.join(path).map_err(|_| GraphError::InvalidPath)?;
        if url.origin() == self.base.origin() && url.path().starts_with(self.base.path()) {
            Ok(url)
        } else {
            Err(GraphError::InvalidPath)
        }
    }
}

fn http_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(timeout.min(Duration::from_secs(30)))
        .timeout(timeout)
        .build()
        .expect("a client with no custom TLS settings always builds")
}

/// Escapes an ID for use as one segment of a path. Graph IDs can hold `/`,
/// `+` and `=`.
pub fn segment(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The media type of an answer, for error messages: only the type itself,
/// without parameters, and only if it looks like one. Never the body.
fn content_type(value: Option<&reqwest::header::HeaderValue>) -> String {
    let Some(value) = value else {
        return "none".into();
    };
    let media = value
        .to_str()
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim();
    let looks_right = !media.is_empty()
        && media.len() <= 64
        && media
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/+-._".contains(&b));
    if looks_right {
        media.to_ascii_lowercase()
    } else {
        "unknown".into()
    }
}

/// Graph sends `Retry-After` in seconds.
fn parse_retry_after(value: &str) -> Option<Duration> {
    value.trim().parse().ok().map(Duration::from_secs)
}

/// One answer, from a plain call or from inside a `$batch`.
#[derive(Debug)]
struct Answer {
    status: StatusCode,
    retry_after: Option<Duration>,
    body: Value,
}

impl Answer {
    fn must_wait(&self) -> bool {
        matches!(
            self.status,
            StatusCode::TOO_MANY_REQUESTS
                | StatusCode::SERVICE_UNAVAILABLE
                | StatusCode::GATEWAY_TIMEOUT
        )
    }

    fn gave_up(self, attempts: u32) -> GraphError {
        if self.status == StatusCode::TOO_MANY_REQUESTS {
            GraphError::Throttled {
                attempts,
                retry_after: self.retry_after,
            }
        } else {
            GraphError::Unavailable { attempts }
        }
    }

    fn into_result(self) -> Result<Value, GraphError> {
        if self.status.is_success() {
            return Ok(self.body);
        }
        Err(match self.status {
            StatusCode::NOT_FOUND => GraphError::NotFound,
            StatusCode::UNAUTHORIZED => GraphError::Unauthorized,
            status => GraphError::Status {
                status: status.as_u16(),
                code: self.body["error"]["code"].as_str().map(str::to_owned),
            },
        })
    }
}

#[cfg(test)]
mod tests;
