//! The followed folders at the provider: the three the app files emails
//! into, made at the top of the mailbox when missing, plus the inbox and
//! Deleted Items (RF04, Arq 5.5). Run before the first round, and before
//! each round after that, so a folder the person deleted comes back.

use triador_connector_api::{ConnectorError, FolderId, MailConnector, SystemFolder};
use triador_store::Connection;
use triador_store::mirror::{self, AccountId, FolderRole};

use crate::round::SyncError;

/// The names of the app's folders, read from the configuration: they are
/// provisional (Arq 5.5, 14 P1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderNames {
    /// "Vale uma olhada".
    pub look: String,
    /// "Promoções e avisos".
    pub promotions: String,
    /// "Perigosos".
    pub dangerous: String,
}

impl Default for FolderNames {
    fn default() -> Self {
        Self {
            look: "Vale uma olhada".into(),
            promotions: "Promoções e avisos".into(),
            dangerous: "Perigosos".into(),
        }
    }
}

impl FolderNames {
    fn of(&self, role: FolderRole) -> Option<&str> {
        match role {
            FolderRole::Look => Some(&self.look),
            FolderRole::Promotions => Some(&self.promotions),
            FolderRole::Dangerous => Some(&self.dangerous),
            FolderRole::Inbox | FolderRole::DeletedItems => None,
        }
    }
}

/// What preparing the folders did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderSetup {
    /// App folders the database had no ID for: found by name, or made.
    pub added: Vec<FolderRole>,
    /// App folders whose stored ID was gone or in Deleted Items: made again
    /// at the top of the mailbox, and read from the start next round.
    pub made_again: Vec<FolderRole>,
}

/// Makes sure every followed folder exists at the provider and that the
/// database has its ID.
///
/// An app folder is followed by its ID, so one the person renamed stays
/// as it is. One that is gone, or that the person deleted into Deleted
/// Items, is made again by its configured name.
pub async fn prepare_folders<C: MailConnector>(
    connector: &C,
    connection: &mut Connection,
    account: AccountId,
    names: &FolderNames,
) -> Result<FolderSetup, SyncError> {
    let inbox = connector.system_folder(SystemFolder::Inbox).await?;
    let deleted = connector.system_folder(SystemFolder::DeletedItems).await?;
    mirror::save_folder(connection, account, FolderRole::Inbox, &inbox)?;
    mirror::save_folder(connection, account, FolderRole::DeletedItems, &deleted)?;

    let mut setup = FolderSetup::default();
    for role in FolderRole::ALL {
        let Some(name) = names.of(role) else {
            continue;
        };
        let stored = mirror::folder(connection, account, role)?;
        if let Some(stored) = &stored
            && still_followed(connector, stored, &deleted).await?
        {
            continue;
        }
        let folder = connector.ensure_folder(name).await?;
        mirror::save_folder(connection, account, role, &folder)?;
        if stored.is_some() {
            setup.made_again.push(role);
        } else {
            setup.added.push(role);
        }
    }
    Ok(setup)
}

/// Whether the folder still exists outside Deleted Items.
async fn still_followed<C: MailConnector>(
    connector: &C,
    folder: &FolderId,
    deleted: &FolderId,
) -> Result<bool, SyncError> {
    match connector.folder_parent(folder).await {
        Ok(parent) => Ok(&parent != deleted),
        Err(ConnectorError::NotFound) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests;
