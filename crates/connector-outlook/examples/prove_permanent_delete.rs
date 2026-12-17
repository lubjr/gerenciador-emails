//! Proves deleting for good against a real Outlook account, on a draft made
//! for the proof and nothing else (RF30, Arq 14 P4).
//!
//! Runs only with the `permanent-delete` feature, on Windows, where the
//! refresh token lives in the Credential Manager:
//!
//! ```text
//! cargo run -p triador-connector-outlook --example prove_permanent_delete \
//!     --features permanent-delete -- local-data/outlook.json
//! ```
//!
//! The file holds the sign-in settings, such as `{ "client_id": "..." }`,
//! and stays in `local-data/`, outside Git. Nothing about the account or the
//! draft is printed.

use tokio::sync::Mutex;
use triador_connector_outlook::auth::{
    AuthConfig, AuthError, RefreshTokenVault, Session, open_in_browser, sign_in,
};
use triador_connector_outlook::connector::OutlookConnector;
use triador_connector_outlook::graph::GraphClient;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("pass the sign-in settings file, such as local-data/outlook.json")?;
    let config: AuthConfig = serde_json::from_str(&std::fs::read_to_string(path)?)?;

    let session = match Session::resume(&config, vault()?).await {
        Err(AuthError::NotSignedIn) => {
            println!("Sign in in the browser window that opens.");
            sign_in(&config, vault()?, open_in_browser).await?
        }
        other => other?,
    };

    let connector = OutlookConnector::new(GraphClient::default(), Mutex::new(session));
    connector.prove_permanent_delete().await?;
    println!("Deleting for good works: the test draft was made, deleted and is gone.");
    Ok(())
}

#[cfg(windows)]
fn vault() -> Result<RefreshTokenVault, Box<dyn std::error::Error>> {
    Ok(RefreshTokenVault::windows()?)
}

#[cfg(not(windows))]
fn vault() -> Result<RefreshTokenVault, Box<dyn std::error::Error>> {
    Err("this proof runs on Windows, where the sign-in is kept".into())
}
