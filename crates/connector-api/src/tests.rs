//! Shows the contract with an in-memory connector, the way adapters and the
//! domain will use it.

use std::collections::HashMap;
use std::pin::pin;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

use super::*;

/// Runs a future that never waits, which is all the in-memory connector needs.
fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    match future.as_mut().poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("the in-memory connector never waits"),
    }
}

fn assert_send<T: Send>(value: T) -> T {
    value
}

#[derive(Default)]
struct Mailbox {
    folders: HashMap<String, FolderId>,
    messages: HashMap<MessageId, FolderId>,
    moves_sent: usize,
}

#[derive(Default)]
struct InMemoryConnector {
    mailbox: Mutex<Mailbox>,
}

impl InMemoryConnector {
    fn with_message(id: &str, folder: &str) -> Self {
        let connector = Self::default();
        connector
            .mailbox
            .lock()
            .unwrap()
            .messages
            .insert(MessageId::new(id), FolderId::new(folder));
        connector
    }
}

impl MailConnector for InMemoryConnector {
    async fn read_changes(
        &self,
        folder: &FolderId,
        _cursor: Option<&DeltaCursor>,
        _since: Option<OffsetDateTime>,
    ) -> ConnectorResult<DeltaPage> {
        let mailbox = self.mailbox.lock().unwrap();
        let mut present: Vec<_> = mailbox
            .messages
            .iter()
            .filter(|(_, at)| *at == folder)
            .collect();
        present.sort();
        let changes = present
            .into_iter()
            .map(|(id, at)| MessageChange::Present {
                id: id.clone(),
                folder: at.clone(),
            })
            .collect();
        Ok(DeltaPage {
            changes,
            cursor: DeltaCursor::new("done"),
            has_more: false,
        })
    }

    async fn read_details(
        &self,
        messages: &[MessageId],
    ) -> ConnectorResult<Vec<ConnectorResult<MessageDetails>>> {
        let mailbox = self.mailbox.lock().unwrap();
        Ok(messages
            .iter()
            .map(|id| {
                let folder = mailbox.messages.get(id).ok_or(ConnectorError::NotFound)?;
                Ok(invented_details(id, folder))
            })
            .collect())
    }

    async fn system_folder(&self, folder: SystemFolder) -> ConnectorResult<FolderId> {
        Ok(FolderId::new(match folder {
            SystemFolder::Inbox => "inbox",
            SystemFolder::DeletedItems => "deleteditems",
        }))
    }

    async fn count_since(&self, folder: &FolderId, _since: OffsetDateTime) -> ConnectorResult<u64> {
        let mailbox = self.mailbox.lock().unwrap();
        Ok(mailbox.messages.values().filter(|at| *at == folder).count() as u64)
    }

    async fn ensure_folder(&self, name: &str) -> ConnectorResult<FolderId> {
        let mut mailbox = self.mailbox.lock().unwrap();
        let next = mailbox.folders.len();
        Ok(mailbox
            .folders
            .entry(name.to_owned())
            .or_insert_with(|| FolderId::new(format!("folder-{next}")))
            .clone())
    }

    async fn folder_parent(&self, folder: &FolderId) -> ConnectorResult<FolderId> {
        let mailbox = self.mailbox.lock().unwrap();
        if mailbox.folders.values().any(|id| id == folder) {
            Ok(FolderId::new("root"))
        } else {
            Err(ConnectorError::NotFound)
        }
    }

    async fn move_message(
        &self,
        message: &MessageId,
        folder: &FolderId,
    ) -> ConnectorResult<MoveOutcome> {
        let mut mailbox = self.mailbox.lock().unwrap();
        let at = mailbox
            .messages
            .get_mut(message)
            .ok_or(ConnectorError::NotFound)?;
        if at == folder {
            return Ok(MoveOutcome::AlreadyThere);
        }
        *at = folder.clone();
        mailbox.moves_sent += 1;
        Ok(MoveOutcome::Moved)
    }

    async fn move_messages(
        &self,
        moves: &[(MessageId, FolderId)],
    ) -> ConnectorResult<Vec<ConnectorResult<MoveOutcome>>> {
        let mut results = Vec::with_capacity(moves.len());
        for (message, folder) in moves {
            results.push(self.move_message(message, folder).await);
        }
        Ok(results)
    }

    async fn locate_messages(
        &self,
        messages: &[MessageId],
    ) -> ConnectorResult<Vec<ConnectorResult<FolderId>>> {
        let mailbox = self.mailbox.lock().unwrap();
        Ok(messages
            .iter()
            .map(|id| {
                mailbox
                    .messages
                    .get(id)
                    .cloned()
                    .ok_or(ConnectorError::NotFound)
            })
            .collect())
    }

    #[cfg(feature = "permanent-delete")]
    async fn delete_permanently(&self, message: &MessageId) -> ConnectorResult<()> {
        let mut mailbox = self.mailbox.lock().unwrap();
        match mailbox.messages.remove(message) {
            Some(_) => Ok(()),
            None => Err(ConnectorError::NotFound),
        }
    }
}

fn invented_details(id: &MessageId, folder: &FolderId) -> MessageDetails {
    MessageDetails {
        id: id.clone(),
        folder: folder.clone(),
        subject: "Assunto inventado".to_owned().into(),
        from: Some(Sender {
            name: "Remetente".into(),
            address: "remetente@exemplo.com.br".into(),
        })
        .into(),
        received_at: OffsetDateTime::UNIX_EPOCH,
        preview: "Começo inventado".to_owned().into(),
        has_attachments: false,
        body: Body {
            is_html: false,
            content: "Corpo inventado".into(),
        }
        .into(),
        web_link: "https://exemplo.invalid/".to_owned().into(),
        size: Some(10),
        list_unsubscribe: None.into(),
        precedence: None.into(),
        authentication_results: Vec::new().into(),
    }
}

/// A domain step written against the port only, as the sync crate will be.
async fn file_into<C: MailConnector>(
    connector: &C,
    message: &MessageId,
    folder_name: &str,
) -> ConnectorResult<MoveOutcome> {
    let folder = connector.ensure_folder(folder_name).await?;
    connector.move_message(message, &folder).await
}

#[test]
fn generic_callers_get_send_futures() {
    let connector = InMemoryConnector::with_message("m1", "inbox");
    let message = MessageId::new("m1");

    let outcome = block_on(assert_send(file_into(&connector, &message, "Perigosos")));

    assert_eq!(outcome, Ok(MoveOutcome::Moved));
}

#[test]
fn moves_come_back_one_result_each_in_order() {
    let connector = InMemoryConnector::with_message("m1", "inbox");
    let archive = block_on(connector.ensure_folder("Arquivo")).unwrap();

    let results = block_on(connector.move_messages(&[
        (MessageId::new("m1"), archive.clone()),
        (MessageId::new("gone"), archive.clone()),
        (MessageId::new("m1"), archive),
    ]))
    .unwrap();

    assert_eq!(
        results,
        vec![
            Ok(MoveOutcome::Moved),
            Err(ConnectorError::NotFound),
            Ok(MoveOutcome::AlreadyThere),
        ]
    );
}

#[test]
fn ensure_folder_twice_returns_the_same_folder() {
    let connector = InMemoryConnector::default();

    let first = block_on(connector.ensure_folder("Vale uma olhada")).unwrap();
    let second = block_on(connector.ensure_folder("Vale uma olhada")).unwrap();

    assert_eq!(first, second);
    assert_eq!(connector.mailbox.lock().unwrap().folders.len(), 1);
}

#[test]
fn moving_twice_moves_once() {
    let connector = InMemoryConnector::with_message("m1", "inbox");
    let message = MessageId::new("m1");

    let first = block_on(file_into(&connector, &message, "Perigosos"));
    let second = block_on(file_into(&connector, &message, "Perigosos"));

    assert_eq!(first, Ok(MoveOutcome::Moved));
    assert_eq!(second, Ok(MoveOutcome::AlreadyThere));
    assert_eq!(connector.mailbox.lock().unwrap().moves_sent, 1);
}

#[cfg(feature = "permanent-delete")]
#[test]
fn repeated_delete_answers_not_found() {
    let connector = InMemoryConnector::with_message("m1", "inbox");
    let message = MessageId::new("m1");

    assert_eq!(block_on(connector.delete_permanently(&message)), Ok(()));
    assert_eq!(
        block_on(connector.delete_permanently(&message)),
        Err(ConnectorError::NotFound)
    );
}

#[test]
fn reading_changes_does_not_change_the_mailbox() {
    let connector = InMemoryConnector::with_message("m1", "inbox");
    let inbox = FolderId::new("inbox");

    let first = block_on(connector.read_changes(&inbox, None, None)).unwrap();
    let again = block_on(connector.read_changes(&inbox, Some(&first.cursor), None)).unwrap();

    assert_eq!(first.changes, again.changes);
    assert!(!first.has_more);
}

#[test]
fn details_come_in_order_with_a_gone_message_in_its_place() {
    let connector = InMemoryConnector::with_message("m1", "inbox");
    let asked = [MessageId::new("m1"), MessageId::new("gone")];

    let details = block_on(connector.read_details(&asked)).unwrap();

    assert_eq!(details.len(), 2);
    assert_eq!(details[0].as_ref().unwrap().id, asked[0]);
    assert_eq!(details[1], Err(ConnectorError::NotFound));
}

#[test]
fn details_never_show_the_message_in_debug_output() {
    let details = invented_details(&MessageId::new("m1"), &FolderId::new("inbox"));
    let printed = format!("{details:?}");
    for text in [
        "Assunto",
        "Remetente",
        "remetente@",
        "Corpo",
        "Começo",
        "exemplo.invalid",
    ] {
        assert!(!printed.contains(text), "{text}");
    }
}
