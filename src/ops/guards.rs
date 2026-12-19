//! Door and guest-wall checks shared by the operation handlers.

use std::collections::HashMap;

use crate::doors::{check_guest_wall, require_right_on, Right};
use crate::error::Result;
use crate::store::DocketStore;
use crate::types::{Caller, Project, ProjectKey, Ticket, TicketId};

pub(super) fn ticket_and_project(
    store: &DocketStore,
    caller: &Caller,
    id: &TicketId,
) -> Result<(Ticket, Project)> {
    let ticket = store.get_ticket(id)?;
    let project = store.get_project(&ticket.project)?;
    check_guest_wall(caller, &project)?;
    Ok((ticket, project))
}

pub(super) fn checked_ticket(
    store: &DocketStore,
    caller: &Caller,
    id: &TicketId,
    right: Right,
) -> Result<(Ticket, Project)> {
    let (ticket, project) = ticket_and_project(store, caller, id)?;
    require_right_on(caller, right, Some(&ticket.project))?;
    Ok((ticket, project))
}

pub(super) fn checked_project(
    store: &DocketStore,
    caller: &Caller,
    key: &ProjectKey,
    right: Right,
) -> Result<Project> {
    let project = store.get_project(key)?;
    check_guest_wall(caller, &project)?;
    require_right_on(caller, right, Some(&project.key))?;
    Ok(project)
}

/// The one visibility predicate for tickets and stream events: the guest wall
/// must pass and the caller must hold `read` on the project. Unknown projects
/// are invisible, never an error that reveals they exist.
pub(crate) fn project_visible(caller: &Caller, project: &Project) -> bool {
    check_guest_wall(caller, project).is_ok()
        && caller.has_right_on(Right::Read.as_str(), Some(&project.key))
}

pub(super) fn visible_tickets(
    store: &DocketStore,
    caller: &Caller,
    tickets: Vec<Ticket>,
) -> Result<Vec<Ticket>> {
    let mut visible = Vec::with_capacity(tickets.len());
    let mut seen: HashMap<ProjectKey, bool> = HashMap::new();
    for ticket in tickets {
        let allowed = match seen.get(&ticket.project) {
            Some(&cached) => cached,
            None => {
                let allowed = store
                    .get_project(&ticket.project)
                    .map(|project| project_visible(caller, &project))
                    .unwrap_or(false);
                seen.insert(ticket.project.clone(), allowed);
                allowed
            }
        };
        if allowed {
            visible.push(ticket);
        }
    }
    Ok(visible)
}
