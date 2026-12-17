//! Sends the oauth2 crate's token requests through reqwest with rustls.

use std::future::Future;
use std::pin::Pin;

use oauth2::{HttpRequest, HttpResponse, http};

pub(super) type Pending =
    Pin<Box<dyn Future<Output = Result<HttpResponse, reqwest::Error>> + Send + 'static>>;

/// A client that never follows redirects, as the oauth2 crate advises for
/// token requests.
pub(super) fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("a client with no custom TLS settings always builds")
}

pub(super) fn send(client: &reqwest::Client) -> impl Fn(HttpRequest) -> Pending + use<> {
    let client = client.clone();
    move |request| {
        let client = client.clone();
        Box::pin(async move {
            let response = client.execute(request.try_into()?).await?;
            let mut answer = http::Response::builder().status(response.status());
            for (name, value) in response.headers() {
                answer = answer.header(name, value);
            }
            let body = response.bytes().await?.to_vec();
            Ok(answer
                .body(body)
                .expect("status and headers come from a valid response"))
        })
    }
}
