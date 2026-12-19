//! The canonical operation table shared by HTTP, CLI, and MCP.

/// One docket operation: its wire name, the door right it needs, and a summary.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct OpSpec {
    pub name: &'static str,
    pub right: &'static str,
    pub summary: &'static str,
}

pub const OP_SPECS: &[OpSpec] = &[
    OpSpec {
        name: "project-create",
        right: "administer",
        summary: "Create a project",
    },
    OpSpec {
        name: "project-list",
        right: "read",
        summary: "List projects",
    },
    OpSpec {
        name: "project-show",
        right: "read",
        summary: "Show a project",
    },
    OpSpec {
        name: "project-archive",
        right: "administer",
        summary: "Archive an idle project",
    },
    OpSpec {
        name: "ticket-file",
        right: "file",
        summary: "File a new ticket",
    },
    OpSpec {
        name: "ticket-show",
        right: "read",
        summary: "Show a ticket",
    },
    OpSpec {
        name: "ticket-list",
        right: "read",
        summary: "List tickets",
    },
    OpSpec {
        name: "ticket-history",
        right: "read",
        summary: "Show ticket event history",
    },
    OpSpec {
        name: "ticket-describe",
        right: "describe",
        summary: "Update title, description, labels",
    },
    OpSpec {
        name: "ticket-plan",
        right: "plan",
        summary: "Update plan, priority, sprint",
    },
    OpSpec {
        name: "ticket-decide",
        right: "decide",
        summary: "Assign or triage a ticket",
    },
    OpSpec {
        name: "ticket-link",
        right: "describe",
        summary: "Add a ticket relation",
    },
    OpSpec {
        name: "ticket-unlink",
        right: "describe",
        summary: "Remove a ticket relation",
    },
    OpSpec {
        name: "promote",
        right: "decide",
        summary: "Commit a Backlog ticket (and backlog children)",
    },
    OpSpec {
        name: "shelve",
        right: "decide",
        summary: "Move Ready/Blocked ticket back to Backlog",
    },
    OpSpec {
        name: "cancel",
        right: "decide",
        summary: "Cancel a ticket with no active dependents",
    },
    OpSpec {
        name: "dep-add",
        right: "plan",
        summary: "Add a blocking dependency between tickets",
    },
    OpSpec {
        name: "claim",
        right: "claim",
        summary: "Claim a Ready or lapsed ticket",
    },
    OpSpec {
        name: "renew",
        right: "claim",
        summary: "Renew an active claim lease",
    },
    OpSpec {
        name: "release",
        right: "claim",
        summary: "Release an active claim back to Ready",
    },
    OpSpec {
        name: "submit",
        right: "claim",
        summary: "Submit a claimed ticket for review",
    },
    OpSpec {
        name: "ticket-status",
        right: "claim",
        summary: "Record progress status note on claimed ticket",
    },
    OpSpec {
        name: "build-link",
        right: "claim",
        summary: "Attach a build ID to a claimed ticket",
    },
    OpSpec {
        name: "accept",
        right: "review",
        summary: "Accept a ticket in Review -> Done",
    },
    OpSpec {
        name: "send-back",
        right: "review",
        summary: "Send a Review ticket back to Ready",
    },
    OpSpec {
        name: "sprint-plan",
        right: "administer",
        summary: "Create a planned sprint",
    },
    OpSpec {
        name: "sprint-start",
        right: "administer",
        summary: "Start a planned sprint",
    },
    OpSpec {
        name: "sprint-close",
        right: "administer",
        summary: "Close the active sprint",
    },
    OpSpec {
        name: "sprint-drop",
        right: "administer",
        summary: "Drop an empty planned sprint",
    },
    OpSpec {
        name: "sprint-list",
        right: "read",
        summary: "List sprints in a project",
    },
    OpSpec {
        name: "sprint-show",
        right: "read",
        summary: "Show a sprint",
    },
    OpSpec {
        name: "queue",
        right: "read",
        summary: "List Ready tickets sorted by priority and seq",
    },
    OpSpec {
        name: "needs",
        right: "read",
        summary: "List caller's open claims and pending reviews",
    },
    OpSpec {
        name: "search",
        right: "read",
        summary: "Full-text search tickets via FTS5",
    },
];

pub fn find_op(name: &str) -> Option<&'static OpSpec> {
    OP_SPECS.iter().find(|spec| spec.name == name)
}
