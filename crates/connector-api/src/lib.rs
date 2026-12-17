//! MailConnector port shared by every mail provider.

mod error;
mod ids;

pub use error::{ConnectorError, ConnectorResult};
pub use ids::{FolderId, MessageId};
