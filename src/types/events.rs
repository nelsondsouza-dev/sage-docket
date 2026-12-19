use serde::{Deserialize, Serialize};

use super::{BadgeId, TicketId};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketEvent {
    pub seq: i64,
    pub ticket: TicketId,
    pub at: i64,
    pub actor: BadgeId,
    pub kind: String,
    pub payload: serde_json::Value,
}
