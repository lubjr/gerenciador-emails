//! Preparing the followed folders against the fake mailbox, on an
//! encrypted test database.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use triador_connector_api::OffsetDateTime;
use triador_store::{DatabaseKey, migrate, open};

use super::*;
use crate::fake_mailbox::{FakeMailbox, invented_email};
use crate::round::sync_folders;

fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    match future.as_mut().poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("the fake mailbox never waits here"),
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    connection: Connection,
    account: AccountId,
    mailbox: FakeMailbox,
}

impl Setup {
    /// A mailbox with only its system folders, and a database with no
    /// folder saved.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut connection = open(
            &dir.path().join("db"),
            Some(&DatabaseKey::from_bytes([9; 32])),
        )
        .unwrap();
        migrate(&mut connection).unwrap();
        let account = mirror::ensure_account(&connection, "outlook", "conta-inventada").unwrap();
        Self {
            _dir: dir,
            connection,
            account,
            mailbox: FakeMailbox::default(),
        }
    }

    fn prepare(&mut self) -> Result<FolderSetup, SyncError> {
        self.prepare_with(&FolderNames::default())
    }

    fn prepare_with(&mut self, names: &FolderNames) -> Result<FolderSetup, SyncError> {
        block_on(prepare_folders(
            &self.mailbox,
            &mut self.connection,
            self.account,
            names,
        ))
    }

    fn stored(&self, role: FolderRole) -> FolderId {
        mirror::folder(&self.connection, self.account, role)
            .unwrap()
            .unwrap()
    }
}

const APP_FOLDERS: [&str; 3] = ["Vale uma olhada", "Promoções e avisos", "Perigosos"];

#[test]
fn preparing_twice_makes_each_folder_once() {
    let mut setup = Setup::new();

    let first = setup.prepare().unwrap();
    let again = setup.prepare().unwrap();

    assert_eq!(
        first.added,
        vec![
            FolderRole::Look,
            FolderRole::Promotions,
            FolderRole::Dangerous
        ]
    );
    assert_eq!(again, FolderSetup::default());
    for name in APP_FOLDERS {
        assert_eq!(setup.mailbox.folders_named(name), 1, "{name}");
    }
    assert_eq!(setup.mailbox.calls().ensure_folder, 3);
    assert_eq!(setup.stored(FolderRole::Inbox), setup.mailbox.inbox());
    assert_eq!(
        setup.stored(FolderRole::DeletedItems),
        setup.mailbox.deleted_items()
    );
}

#[test]
fn a_folder_the_person_made_already_is_used() {
    let mut setup = Setup::new();
    let theirs = setup.mailbox.add_folder("Perigosos");

    setup.prepare().unwrap();

    assert_eq!(setup.stored(FolderRole::Dangerous), theirs);
    assert_eq!(setup.mailbox.folders_named("Perigosos"), 1);
}

#[test]
fn a_folder_the_person_deleted_is_made_again() {
    let mut setup = Setup::new();
    setup.prepare().unwrap();
    let old = setup.stored(FolderRole::Dangerous);
    let at = OffsetDateTime::UNIX_EPOCH + Duration::from_secs(1_765_000_000);
    setup.mailbox.deliver(invented_email("m1", &old, at));
    block_on(sync_folders(
        &setup.mailbox,
        &crate::triage::untouched(),
        &mut setup.connection,
        setup.account,
        None,
        triador_connector_api::OffsetDateTime::UNIX_EPOCH,
    ))
    .unwrap();

    setup.mailbox.delete_folder(&old);
    let made = setup.prepare().unwrap();

    assert_eq!(made.made_again, vec![FolderRole::Dangerous]);
    let new = setup.stored(FolderRole::Dangerous);
    assert_ne!(new, old);
    assert_eq!(setup.mailbox.folders_named("Perigosos"), 1);
    let shown = mirror::count_by_folder(&setup.connection, setup.account).unwrap();
    assert!(shown.contains(&(FolderRole::Dangerous, 0)));
    assert_eq!(
        mirror::cursor(&setup.connection, setup.account, FolderRole::Dangerous).unwrap(),
        None
    );
}

#[test]
fn a_folder_gone_for_good_is_made_again() {
    let mut setup = Setup::new();
    setup.prepare().unwrap();
    let old = setup.stored(FolderRole::Look);

    setup.mailbox.purge_folder(&old);
    let made = setup.prepare().unwrap();

    assert_eq!(made.made_again, vec![FolderRole::Look]);
    assert_ne!(setup.stored(FolderRole::Look), old);
    assert_eq!(setup.mailbox.folders_named("Vale uma olhada"), 1);
}

#[test]
fn a_folder_the_person_renamed_is_kept() {
    let mut setup = Setup::new();
    setup.prepare().unwrap();
    let kept = setup.stored(FolderRole::Promotions);

    setup.mailbox.rename_folder(&kept, "Ofertas");
    let again = setup.prepare().unwrap();

    assert_eq!(again, FolderSetup::default());
    assert_eq!(setup.stored(FolderRole::Promotions), kept);
    assert_eq!(setup.mailbox.folders_named("Promoções e avisos"), 0);
    assert_eq!(setup.mailbox.calls().ensure_folder, 3);
}

#[test]
fn the_names_come_from_the_configuration() {
    let mut setup = Setup::new();
    let names = FolderNames {
        look: "Olhar depois".into(),
        promotions: "Ofertas".into(),
        dangerous: "Suspeitos".into(),
    };

    setup.prepare_with(&names).unwrap();

    for name in ["Olhar depois", "Ofertas", "Suspeitos"] {
        assert_eq!(setup.mailbox.folders_named(name), 1, "{name}");
    }
    for name in APP_FOLDERS {
        assert_eq!(setup.mailbox.folders_named(name), 0, "{name}");
    }
}

#[test]
fn after_preparing_every_folder_is_followed() {
    let mut setup = Setup::new();
    setup.prepare().unwrap();

    let summary = block_on(sync_folders(
        &setup.mailbox,
        &crate::triage::untouched(),
        &mut setup.connection,
        setup.account,
        None,
        triador_connector_api::OffsetDateTime::UNIX_EPOCH,
    ))
    .unwrap();

    assert!(summary.not_set_up.is_empty());
    assert_eq!(summary.folders.len(), 5);
}

#[test]
fn a_dropped_connection_stops_preparing() {
    let mut setup = Setup::new();
    setup.mailbox.offline_from(1);

    let stopped = setup.prepare();

    assert!(matches!(stopped, Err(SyncError::Offline)));
    assert!(
        mirror::folder(&setup.connection, setup.account, FolderRole::Inbox)
            .unwrap()
            .is_none()
    );
}
