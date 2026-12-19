use thiserror::Error;

pub type Result<T> = std::result::Result<T, DocketError>;

#[derive(Debug, Error)]
pub enum DocketError {
    #[error("bad request: {0}")]
    BadRequest(String),

    #[error("unauthorized: {0}")]
    Unauthorized(String),

    #[error("forbidden: {0}")]
    Forbidden(String),

    #[error("door closed ({door}): {detail}")]
    DoorClosed { door: String, detail: String },

    #[error("guest wall blocks {audience} project for visitor badge {badge}")]
    GuestWall { audience: String, badge: String },

    #[error("not found: {0}")]
    NotFound(String),

    #[error("conflict: {0}")]
    Conflict(String),

    #[error("validation error: {0}")]
    Validation(String),

    #[error("payload exceeds {limit} bytes (got {actual})")]
    TooLarge { limit: usize, actual: usize },

    #[error("badge office unavailable: {0}")]
    BadgeUnavailable(String),

    #[error("storage error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

impl DocketError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::BadRequest(_) => "bad_request",
            Self::Unauthorized(_) => "unauthorized",
            Self::Forbidden(_) => "forbidden",
            Self::DoorClosed { .. } => "door_closed",
            Self::GuestWall { .. } => "guest_wall",
            Self::NotFound(_) => "not_found",
            Self::Conflict(_) => "conflict",
            Self::Validation(_) => "validation_error",
            Self::TooLarge { .. } => "payload_too_large",
            Self::BadgeUnavailable(_) => "badge_unavailable",
            Self::Sqlite(_) => "storage_error",
            Self::Serde(_) => "serialization_error",
            Self::Io(_) => "io_error",
        }
    }

    pub fn status_code(&self) -> u16 {
        match self {
            Self::BadRequest(_) | Self::Validation(_) | Self::Serde(_) => 400,
            Self::Unauthorized(_) => 401,
            Self::Forbidden(_) | Self::DoorClosed { .. } | Self::GuestWall { .. } => 403,
            Self::NotFound(_) => 404,
            Self::Conflict(_) => 409,
            Self::TooLarge { .. } => 413,
            Self::BadgeUnavailable(_) => 503,
            Self::Sqlite(_) | Self::Io(_) => 500,
        }
    }
}
