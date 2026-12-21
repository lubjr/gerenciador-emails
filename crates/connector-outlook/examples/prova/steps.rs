//! The proof's steps. Each answers one report line: what it did, how long
//! it took and whether it worked, with no message content.

use std::fmt;
use std::time::{Duration, Instant};

use triador_connector_api::{FolderId, MessageChange, MoveOutcome};
use triador_connector_outlook::connector::{
    DeleteProofError, DeleteProofStage, OutlookConnector, TEST_DRAFT_SUBJECT, TokenSource,
};

/// The folder the proof makes and moves its drafts into.
pub const TEST_FOLDER: &str = "Triador teste";

/// The most delta pages read in one run, so a loop on a bad link ends.
const MAX_PAGES: u32 = 1000;

/// One report line.
pub struct Line {
    pub step: &'static str,
    pub ok: bool,
    pub took: Duration,
    pub what: String,
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let verdict = if self.ok { "ok" } else { "erro" };
        write!(
            f,
            "- {}: {verdict}, {:.1} s, {}",
            self.step,
            self.took.as_secs_f64(),
            self.what
        )
    }
}

async fn timed<F>(step: &'static str, work: F) -> Line
where
    F: Future<Output = Result<String, String>>,
{
    let started = Instant::now();
    let result = work.await;
    let took = started.elapsed();
    match result {
        Ok(what) => Line {
            step,
            ok: true,
            took,
            what,
        },
        Err(what) => Line {
            step,
            ok: false,
            took,
            what,
        },
    }
}

/// Whether the signed-in account is the test account.
pub async fn account_matches<T: TokenSource>(
    connector: &OutlookConnector<T>,
    account: &str,
) -> Result<bool, String> {
    connector
        .is_signed_in_as(account)
        .await
        .map_err(|error| format!("Não deu para conferir a conta: {error}"))
}

/// Reads the inbox's changes from the start to the end.
pub async fn delta<T: TokenSource>(connector: &OutlookConnector<T>) -> Line {
    timed("delta", async {
        let inbox = FolderId::new("inbox");
        let (mut pages, mut present, mut removed) = (0, 0, 0);
        let mut cursor = None;
        loop {
            let page = connector
                .read_changes(&inbox, cursor.as_ref(), None)
                .await
                .map_err(|error| error.to_string())?;
            pages += 1;
            for change in &page.changes {
                match change {
                    MessageChange::Present { .. } => present += 1,
                    MessageChange::Removed { .. } => removed += 1,
                }
            }
            cursor = Some(page.cursor);
            if !page.has_more {
                break;
            }
            if pages >= MAX_PAGES {
                return Err(format!("parei depois de {MAX_PAGES} páginas"));
            }
        }
        Ok(format!(
            "{pages} página(s), {present} e-mail(s) presentes, {removed} removido(s)"
        ))
    })
    .await
}

/// Ensures the test folder twice: the second call has to find the first.
pub async fn folder<T: TokenSource>(connector: &OutlookConnector<T>) -> Line {
    timed("pasta", async {
        let first = connector
            .ensure_folder(TEST_FOLDER)
            .await
            .map_err(|error| error.to_string())?;
        let second = connector
            .ensure_folder(TEST_FOLDER)
            .await
            .map_err(|error| error.to_string())?;
        if first == second {
            Ok("a segunda chamada achou a mesma pasta".into())
        } else {
            Err("a segunda chamada deu outra pasta".into())
        }
    })
    .await
}

/// Makes a test draft and moves it twice: the second move must send
/// nothing. The draft stays in the test folder.
pub async fn move_twice<T: TokenSource>(connector: &OutlookConnector<T>) -> Line {
    timed("mover", async {
        let draft = connector
            .create_test_draft()
            .await
            .map_err(|error| error.to_string())?;
        let folder = connector
            .ensure_folder(TEST_FOLDER)
            .await
            .map_err(|error| error.to_string())?;
        let mut outcomes = Vec::new();
        for _ in 0..2 {
            outcomes.push(
                connector
                    .move_message(&draft, &folder)
                    .await
                    .map_err(|error| error.to_string())?,
            );
        }
        if outcomes == [MoveOutcome::Moved, MoveOutcome::AlreadyThere] {
            Ok("a 1ª chamada moveu e a 2ª viu que já estava lá".into())
        } else {
            Err(format!(
                "esperava mover e depois já estar lá, veio {outcomes:?}"
            ))
        }
    })
    .await
}

/// Makes a test draft, deletes that draft for good and checks it is gone.
pub async fn delete_draft<T: TokenSource>(connector: &OutlookConnector<T>) -> Line {
    timed("apagar-rascunho", async {
        let took = connector
            .prove_permanent_delete()
            .await
            .map_err(|failure| delete_failure(&failure))?;
        Ok(format!(
            "o rascunho de teste foi criado, apagado de vez e {}",
            gone_after(took)
        ))
    })
    .await
}

/// How long the deleted draft took to go, as the report says it.
pub fn gone_after(took: Duration) -> String {
    match took.as_secs() {
        0 => "sumiu na hora".into(),
        1 => "sumiu depois de 1 segundo".into(),
        secs => format!("sumiu depois de {secs} segundos"),
    }
}

/// The report line for a failed delete proof: which step stopped and
/// whether the test draft may be left in Drafts.
pub fn delete_failure(failure: &DeleteProofError) -> String {
    let error = &failure.error;
    match failure.stage {
        DeleteProofStage::Create => {
            format!("parou ao criar o rascunho de teste, nenhum rascunho sobrou ({error})")
        }
        DeleteProofStage::Delete => format!(
            "parou ao apagar: o rascunho \"{TEST_DRAFT_SUBJECT}\" ficou em Rascunhos ({error})"
        ),
        DeleteProofStage::Check => format!(
            "parou ao conferir se sumiu: veja se o rascunho \"{TEST_DRAFT_SUBJECT}\" ficou em Rascunhos ({error})"
        ),
    }
}
