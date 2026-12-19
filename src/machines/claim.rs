use crate::error::{DocketError, Result};
use crate::types::{validate_lease_ms, BadgeId, Claim, TicketState};

pub fn apply_claim(
    state: &TicketState,
    holder: BadgeId,
    now: i64,
    lease_ms: i64,
    stream_seq: i64,
) -> Result<TicketState> {
    let lease_ms = validate_lease_ms(lease_ms)?;
    let until = now
        .checked_add(lease_ms)
        .ok_or_else(|| DocketError::Validation("lease overflow".into()))?;
    match state {
        TicketState::Ready { last_epoch } => Ok(TicketState::Claimed(Claim {
            holder,
            epoch: last_epoch + 1,
            until,
            badge_stream_seq: stream_seq,
        })),
        TicketState::Claimed(cur) => {
            if cur.holder == holder && cur.until > now {
                Ok(TicketState::Claimed(Claim {
                    holder,
                    epoch: cur.epoch,
                    until,
                    badge_stream_seq: cur.badge_stream_seq.max(stream_seq),
                }))
            } else if cur.until <= now {
                Ok(TicketState::Claimed(Claim {
                    holder,
                    epoch: cur.epoch + 1,
                    until,
                    badge_stream_seq: stream_seq,
                }))
            } else {
                Err(DocketError::Conflict(format!(
                    "ticket already claimed by {} until {}",
                    cur.holder, cur.until
                )))
            }
        }
        other => Err(DocketError::Conflict(format!(
            "cannot claim ticket in state {}",
            other.kind_name()
        ))),
    }
}

fn lease_until(now: i64, lease_ms: i64) -> Result<i64> {
    let lease_ms = validate_lease_ms(lease_ms)?;
    now.checked_add(lease_ms)
        .ok_or_else(|| DocketError::Validation("lease overflow".into()))
}

fn claimed_or_conflict<'a>(state: &'a TicketState, verb: &str) -> Result<&'a Claim> {
    match state {
        TicketState::Claimed(cur) => Ok(cur),
        other => Err(DocketError::Conflict(format!(
            "cannot {verb} ticket in state {}",
            other.kind_name()
        ))),
    }
}

fn check_holder(cur: &Claim, holder: &BadgeId) -> Result<()> {
    if &cur.holder != holder {
        return Err(DocketError::Conflict(format!(
            "claim held by {}, not {holder}",
            cur.holder
        )));
    }
    Ok(())
}

fn check_epoch(cur: &Claim, expected_epoch: Option<u64>) -> Result<()> {
    if let Some(ep) = expected_epoch {
        if ep != cur.epoch {
            return Err(DocketError::Conflict(format!(
                "stale epoch: expected {ep}, actual {}",
                cur.epoch
            )));
        }
    }
    Ok(())
}

fn check_live(cur: &Claim, now: i64) -> Result<()> {
    if cur.until <= now {
        return Err(DocketError::Conflict("claim already expired".into()));
    }
    Ok(())
}

fn check_claim(
    state: &TicketState,
    holder: &BadgeId,
    expected_epoch: Option<u64>,
    now: i64,
    verb: &str,
) -> Result<Claim> {
    let cur = claimed_or_conflict(state, verb)?;
    check_holder(cur, holder)?;
    check_epoch(cur, expected_epoch)?;
    check_live(cur, now)?;
    Ok(cur.clone())
}

pub fn apply_renew(
    state: &TicketState,
    holder: &BadgeId,
    expected_epoch: Option<u64>,
    now: i64,
    lease_ms: i64,
) -> Result<TicketState> {
    let until = lease_until(now, lease_ms)?;
    let cur = check_claim(state, holder, expected_epoch, now, "renew")?;
    Ok(TicketState::Claimed(Claim {
        holder: cur.holder.clone(),
        epoch: cur.epoch,
        until,
        badge_stream_seq: cur.badge_stream_seq,
    }))
}

pub fn apply_release(
    state: &TicketState,
    holder: &BadgeId,
    expected_epoch: Option<u64>,
    now: i64,
) -> Result<TicketState> {
    let cur = check_claim(state, holder, expected_epoch, now, "release")?;
    Ok(TicketState::Ready {
        last_epoch: cur.epoch,
    })
}

pub fn apply_submit(
    state: &TicketState,
    holder: &BadgeId,
    expected_epoch: Option<u64>,
    now: i64,
) -> Result<TicketState> {
    let cur = check_claim(state, holder, expected_epoch, now, "submit")?;
    Ok(TicketState::Review {
        submitter: holder.clone(),
        epoch: cur.epoch,
    })
}

pub fn apply_expire(state: &TicketState, now: i64) -> Option<TicketState> {
    match state {
        TicketState::Claimed(cur) if cur.until <= now => Some(TicketState::Ready {
            last_epoch: cur.epoch,
        }),
        _ => None,
    }
}

pub fn apply_revoke(state: &TicketState, event_seq: i64) -> Option<TicketState> {
    match state {
        TicketState::Claimed(cur) if event_seq > cur.badge_stream_seq => Some(TicketState::Ready {
            last_epoch: cur.epoch,
        }),
        _ => None,
    }
}
