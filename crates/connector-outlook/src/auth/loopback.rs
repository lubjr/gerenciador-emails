//! Receives the answer of the Microsoft sign-in page on a local address,
//! `127.0.0.1` on a free port, so the app never sees the password (RF01).

use oauth2::{AuthorizationCode, CsrfToken};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

use super::AuthError;

const PAGE: &str = "<!doctype html><meta charset=\"utf-8\"><title>Triador</title>\
<p>Pode fechar esta aba e voltar ao Triador.</p>";

pub(super) struct Loopback {
    listener: TcpListener,
}

impl Loopback {
    pub(super) async fn bind() -> Result<Self, AuthError> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(AuthError::Io)?;
        Ok(Self { listener })
    }

    pub(super) fn redirect_uri(&self) -> Result<String, AuthError> {
        let port = self.listener.local_addr().map_err(AuthError::Io)?.port();
        Ok(format!("http://127.0.0.1:{port}"))
    }

    /// Waits for the browser to come back and returns the code, after
    /// checking that the state is the one this sign-in sent.
    pub(super) async fn wait_for_code(
        self,
        state: &CsrfToken,
    ) -> Result<AuthorizationCode, AuthError> {
        loop {
            let (mut stream, _) = self.listener.accept().await.map_err(AuthError::Io)?;
            let Some(query) = read_query(&mut stream).await? else {
                // Anything but the redirect itself, such as a favicon request.
                respond(&mut stream, "404 Not Found", "").await;
                continue;
            };
            respond(&mut stream, "200 OK", PAGE).await;
            return code_from(&query, state);
        }
    }
}

/// Reads the request line and returns the query of `GET /?...`, or `None`
/// for any other path.
async fn read_query(stream: &mut TcpStream) -> Result<Option<String>, AuthError> {
    let mut buffer = vec![0; 8 * 1024];
    let mut filled = 0;
    while !buffer[..filled].windows(2).any(|pair| pair == b"\r\n") {
        if filled == buffer.len() {
            return Ok(None);
        }
        let read = stream
            .read(&mut buffer[filled..])
            .await
            .map_err(AuthError::Io)?;
        if read == 0 {
            return Ok(None);
        }
        filled += read;
    }
    let request = String::from_utf8_lossy(&buffer[..filled]);
    let target = request.split_whitespace().nth(1).unwrap_or_default();
    Ok(target.strip_prefix("/?").map(str::to_owned))
}

fn code_from(query: &str, state: &CsrfToken) -> Result<AuthorizationCode, AuthError> {
    let Ok(url) = Url::parse(&format!("http://127.0.0.1/?{query}")) else {
        return Err(AuthError::BadRedirect);
    };
    let value = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    if value("state").as_deref() != Some(state.secret().as_str()) {
        return Err(AuthError::StateMismatch);
    }
    if let Some(error) = value("error") {
        return Err(AuthError::Denied(error));
    }
    value("code")
        .map(AuthorizationCode::new)
        .ok_or(AuthError::BadRedirect)
}

async fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    // The browser only shows this page; a failure here changes nothing.
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}
