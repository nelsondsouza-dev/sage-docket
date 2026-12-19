mod door;
mod events;
mod ids;
mod project;
mod relations;
mod sprint;
mod ticket;
mod validate;

pub use door::{Caller, DocketDoorGrant, DoorScope};
pub use events::TicketEvent;
pub use ids::{BadgeId, ProjectKey, TicketId};
pub use project::{Audience, BadgeKind, Project, ProjectLife};
pub use relations::{Dependency, Relation, RelationKind};
pub use sprint::{Sprint, SprintLife};
pub use ticket::{Claim, Priority, Ticket, TicketState};
pub use validate::{
    normalize_labels, validate_lease_ms, validate_slug, validate_text, validate_title,
};

pub const MIN_LEASE_MS: i64 = 60_000;
pub const MAX_LEASE_MS: i64 = 86_400_000;
pub const MAX_TITLE_BYTES: usize = 200;
pub const MAX_TEXT_BYTES: usize = 16_384;
pub const DEFAULT_PAGE_LIMIT: usize = 50;
pub const MAX_PAGE_LIMIT: usize = 200;
pub const MAX_JSON_OUTPUT_BYTES: usize = 32_768;
pub const MAX_LABELS: usize = 32;
