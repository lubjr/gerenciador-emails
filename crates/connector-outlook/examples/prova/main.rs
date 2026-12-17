//! Proof tool for the owner: runs each connector step against the Outlook
//! test account and reports counts, times and results only (Arq 9.3, 10).
//!
//! Built on Windows by CI as `prova.exe`, the only binary with the
//! `permanent-delete` feature. How to run it: `docs/prova-outlook.md`.
//!
//! It refuses to work on any account but the test account given on each
//! run, and it never prints or stores that address, a subject, a sender or
//! a body. Nothing is logged.

// The test build runs `run` directly, so `main` and its helpers go unused.
#![cfg_attr(test, allow(dead_code))]

mod steps;
#[cfg(test)]
mod tests;

use std::io::Write;
use std::process::ExitCode;

use tokio::sync::Mutex;
use triador_connector_outlook::auth::{
    AuthConfig, AuthError, RefreshTokenVault, Session, open_in_browser, sign_in,
};
use triador_connector_outlook::connector::OutlookConnector;
use triador_connector_outlook::graph::GraphClient;

const DEFAULT_CONFIG: &str = "local-data/outlook.json";
const ACCOUNT_VARIABLE: &str = "TRIADOR_CONTA_TESTE";

const USAGE: &str = "\
Uso: prova <comando> --conta <endereço da conta de teste> [--config <arquivo>]

Comandos:
  login            abre o navegador para entrar na conta de teste
  whoami           confere se a conta conectada é a conta de teste
  delta            lê as mudanças da Caixa de Entrada até o fim
  pasta            garante a pasta \"Triador teste\" duas vezes
  mover            cria um rascunho e move para a pasta duas vezes
  apagar-rascunho  cria um rascunho e apaga esse rascunho de vez
  relatorio        roda tudo acima, menos o login, e mostra o resultado

A conta também pode vir da variável TRIADOR_CONTA_TESTE.
O arquivo de configuração padrão é local-data/outlook.json.";

/// What the owner asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Login,
    Whoami,
    Delta,
    Folder,
    Move,
    DeleteDraft,
    Report,
}

impl Command {
    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "login" => Self::Login,
            "whoami" => Self::Whoami,
            "delta" => Self::Delta,
            "pasta" => Self::Folder,
            "mover" => Self::Move,
            "apagar-rascunho" => Self::DeleteDraft,
            "relatorio" | "relatório" => Self::Report,
            _ => return None,
        })
    }
}

/// The command line, read.
#[derive(Debug, PartialEq, Eq)]
struct Args {
    command: Command,
    account: Option<String>,
    config: String,
}

fn parse_args(words: &[String], account_variable: Option<String>) -> Result<Args, String> {
    let mut command = None;
    let mut account = account_variable.filter(|value| !value.trim().is_empty());
    let mut config = DEFAULT_CONFIG.to_owned();
    let mut words = words.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--conta" => {
                account = Some(
                    words
                        .next()
                        .ok_or("falta o endereço depois de --conta")?
                        .clone(),
                )
            }
            "--config" => {
                config = words
                    .next()
                    .ok_or("falta o arquivo depois de --config")?
                    .clone()
            }
            other if command.is_none() => {
                command =
                    Some(Command::parse(other).ok_or(format!("comando desconhecido: {other}"))?);
            }
            other => return Err(format!("não entendi: {other}")),
        }
    }
    Ok(Args {
        command: command.ok_or("falta o comando")?,
        account,
        config,
    })
}

#[tokio::main]
async fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let mut out = std::io::stdout();
    if words.is_empty() || words.iter().any(|word| word == "--help" || word == "ajuda") {
        let _ = writeln!(out, "{USAGE}");
        return ExitCode::SUCCESS;
    }
    let args = match parse_args(&words, std::env::var(ACCOUNT_VARIABLE).ok()) {
        Ok(args) => args,
        Err(problem) => {
            let _ = writeln!(out, "{problem}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let config = match read_config(&args.config) {
        Ok(config) => config,
        Err(problem) => {
            let _ = writeln!(out, "{problem}");
            return ExitCode::FAILURE;
        }
    };
    let code = run(
        &args,
        &config,
        GraphClient::default(),
        &windows_vault,
        &mut out,
    )
    .await;
    ExitCode::from(code)
}

fn read_config(path: &str) -> Result<AuthConfig, String> {
    let text = std::fs::read_to_string(path).map_err(|_| {
        format!(
            "Não achei o arquivo de configuração {path}.\n\
             Crie esse arquivo com o client ID do app no Entra, assim:\n\
             {{ \"client_id\": \"...\" }}\n\
             Ou indique outro arquivo com --config."
        )
    })?;
    serde_json::from_str(&text)
        .map_err(|_| format!("O arquivo {path} não está no formato {{ \"client_id\": \"...\" }}."))
}

#[cfg(windows)]
fn windows_vault() -> Result<RefreshTokenVault, AuthError> {
    RefreshTokenVault::windows()
}

#[cfg(not(windows))]
fn windows_vault() -> Result<RefreshTokenVault, AuthError> {
    Err(AuthError::Io(std::io::Error::other(
        "a prova roda no Windows, onde o login fica guardado",
    )))
}

type Vault<'a> = &'a (dyn Fn() -> Result<RefreshTokenVault, AuthError> + Sync);

/// Runs one command and answers the exit code.
async fn run(
    args: &Args,
    config: &AuthConfig,
    graph: GraphClient,
    vault: Vault<'_>,
    out: &mut dyn Write,
) -> u8 {
    match try_run(args, config, graph, vault, out).await {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(problem) => {
            let _ = writeln!(out, "{problem}");
            1
        }
    }
}

/// `Ok(false)` when a step failed and the report says so.
async fn try_run(
    args: &Args,
    config: &AuthConfig,
    graph: GraphClient,
    vault: Vault<'_>,
    out: &mut dyn Write,
) -> Result<bool, String> {
    let account = args.account.as_deref().map(str::trim);
    let session = if args.command == Command::Login {
        let account = account.ok_or(NO_ACCOUNT)?;
        let _ = writeln!(
            out,
            "Entre na conta de teste na janela do navegador que vai abrir."
        );
        let session = sign_in(config, vault().map_err(explain)?, open_in_browser)
            .await
            .map_err(explain)?;
        let connector = OutlookConnector::new(graph, Mutex::new(session));
        if !steps::account_matches(&connector, account).await? {
            vault().and_then(|vault| vault.forget()).map_err(explain)?;
            return Err(WRONG_ACCOUNT_AFTER_LOGIN.into());
        }
        let _ = writeln!(out, "Login feito. A conta conectada é a conta de teste.");
        return Ok(true);
    } else {
        Session::resume(config, vault().map_err(explain)?)
            .await
            .map_err(explain)?
    };
    let account = account.ok_or(NO_ACCOUNT)?;
    let connector = OutlookConnector::new(graph, Mutex::new(session));
    if !steps::account_matches(&connector, account).await? {
        return Err(WRONG_ACCOUNT.into());
    }

    let lines = match args.command {
        Command::Login => unreachable!("handled above"),
        Command::Whoami => {
            let _ = writeln!(out, "A conta conectada é a conta de teste.");
            return Ok(true);
        }
        Command::Delta => vec![steps::delta(&connector).await],
        Command::Folder => vec![steps::folder(&connector).await],
        Command::Move => vec![steps::move_twice(&connector).await],
        Command::DeleteDraft => vec![steps::delete_draft(&connector).await],
        Command::Report => {
            let _ = writeln!(out, "Relatório da prova do conector Outlook");
            let _ = writeln!(out, "- conta: é a conta de teste");
            vec![
                steps::delta(&connector).await,
                steps::folder(&connector).await,
                steps::move_twice(&connector).await,
                steps::delete_draft(&connector).await,
            ]
        }
    };
    let mut all_ok = true;
    for line in &lines {
        all_ok &= line.ok;
        let _ = writeln!(out, "{line}");
    }
    Ok(all_ok)
}

const NO_ACCOUNT: &str = "Falta a conta de teste. Passe --conta <endereço> ou defina a \
                          variável TRIADOR_CONTA_TESTE.";

const WRONG_ACCOUNT: &str = "A conta conectada não é a conta de teste informada. Nada foi \
                             feito. Para trocar de conta, rode: prova login --conta <endereço>";

const WRONG_ACCOUNT_AFTER_LOGIN: &str = "A conta que entrou não é a conta de teste informada. \
                                         O login foi descartado e nada foi feito.";

/// What to do about a sign-in problem, in the owner's words.
fn explain(error: AuthError) -> String {
    match error {
        AuthError::NotSignedIn => "Nenhuma conta conectada.\n\
             Rode primeiro: prova login --conta <endereço da conta de teste>\n\
             Depois rode o comando de novo."
            .into(),
        AuthError::TokenRefused(code)
            if ["invalid_grant", "interaction_required"].contains(&code.as_str()) =>
        {
            "O login guardado não vale mais. Rode: prova login --conta <endereço>".into()
        }
        AuthError::TimedOut => {
            "O login não foi concluído a tempo. Rode prova login de novo.".into()
        }
        AuthError::Denied(_) => "O login foi recusado na página da Microsoft.".into(),
        other => format!("O login falhou: {other}"),
    }
}
