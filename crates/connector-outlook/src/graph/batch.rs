//! `$batch`: up to 20 calls per request, each answer handled on its own.

use std::collections::HashMap;
use std::time::Duration;

use crate::auth::AccessToken;
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Answer, GraphClient, GraphError, GraphRequest, IMMUTABLE_ID, parse_retry_after};

/// The most calls Graph takes in one `$batch`.
pub const BATCH_LIMIT: usize = 20;

#[derive(Deserialize)]
struct BatchAnswer {
    responses: Vec<ItemAnswer>,
}

#[derive(Deserialize)]
struct ItemAnswer {
    id: String,
    status: u16,
    #[serde(default)]
    headers: HashMap<String, String>,
    #[serde(default)]
    body: Value,
}

impl GraphClient {
    /// Sends `requests` in `$batch` calls of up to 20 and gives back one
    /// result per request, in the same order.
    ///
    /// A throttled or unavailable item is sent again in a later `$batch`,
    /// alone with the others in the same state, under the same retry rules.
    /// The outer `Err` is for a `$batch` call that failed as a whole, or for
    /// a path that would leave Graph, in which case nothing is sent.
    pub async fn send_batch(
        &self,
        token: &AccessToken,
        requests: &[GraphRequest],
    ) -> Result<Vec<Result<Value, GraphError>>, GraphError> {
        for request in requests {
            self.url(&request.path)?;
        }
        let mut results = Vec::with_capacity(requests.len());
        for chunk in requests.chunks(BATCH_LIMIT) {
            results.extend(self.send_chunk(token, chunk).await?);
        }
        Ok(results)
    }

    async fn send_chunk(
        &self,
        token: &AccessToken,
        chunk: &[GraphRequest],
    ) -> Result<Vec<Result<Value, GraphError>>, GraphError> {
        let mut results: Vec<Option<Result<Value, GraphError>>> =
            chunk.iter().map(|_| None).collect();
        let mut pending: Vec<usize> = (0..chunk.len()).collect();
        let mut attempt = 1;
        while !pending.is_empty() {
            let items: Vec<Value> = pending.iter().map(|&i| item(i, &chunk[i])).collect();
            let batch =
                GraphRequest::with_body(Method::POST, "$batch", json!({ "requests": items }));
            let answer: BatchAnswer = serde_json::from_value(self.send(token, &batch).await?)
                .map_err(|_| GraphError::BadAnswer("the $batch answer has no responses".into()))?;

            let mut waiting = Vec::new();
            let mut longest: Option<Duration> = None;
            for item in answer.responses {
                let Some(i) = item.id.parse().ok().filter(|i| pending.contains(i)) else {
                    continue;
                };
                let answer = Answer {
                    status: StatusCode::from_u16(item.status)
                        .map_err(|_| GraphError::BadAnswer("invalid status in $batch".into()))?,
                    retry_after: header(&item.headers, "Retry-After").and_then(parse_retry_after),
                    body: item.body,
                };
                if answer.must_wait() {
                    longest = longest.max(answer.retry_after);
                    waiting.push((i, answer));
                } else {
                    results[i] = Some(answer.into_result());
                }
            }

            if waiting.is_empty() {
                break;
            }
            match self.retry.wait(attempt, longest) {
                Some(wait) => {
                    tracing::warn!(
                        items = waiting.len(),
                        attempt,
                        wait_ms = wait.as_millis(),
                        "graph asked to wait inside a batch"
                    );
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                    pending = waiting.into_iter().map(|(i, _)| i).collect();
                }
                None => {
                    for (i, answer) in waiting {
                        results[i] = Some(Err(answer.gave_up(attempt)));
                    }
                    break;
                }
            }
        }
        Ok(results
            .into_iter()
            .map(|result| {
                result.unwrap_or_else(|| {
                    Err(GraphError::BadAnswer(
                        "no answer for this call in $batch".into(),
                    ))
                })
            })
            .collect())
    }
}

/// One call inside a `$batch`, with the immutable ID header of its own.
fn item(id: usize, request: &GraphRequest) -> Value {
    let mut item = json!({
        "id": id.to_string(),
        "method": request.method.as_str(),
        "url": format!("/{}", request.path),
        "headers": { "Prefer": IMMUTABLE_ID },
    });
    if let Some(body) = &request.body {
        item["body"] = body.clone();
        item["headers"]["Content-Type"] = "application/json".into();
    }
    item
}

/// Header names are case-insensitive, also inside `$batch`.
fn header<'a>(headers: &'a HashMap<String, String>, name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}
