use serde::{Deserialize, Serialize};

use crate::badge_client::BadgeClient;
use crate::error::{DocketError, Result};
use crate::store::DocketStore;
use crate::types::BadgeId;

/// Meta key holding the clock time (ms) of the last successful badge-stream
/// sync. Written only after a poll fully succeeds, so a failed poll can never
/// freshen the recorded health.
pub const LAST_SYNC_META_KEY: &str = "badge_stream_last_sync_at";

/// Bounded staleness ceiling for badge-stream health gates (ms). The
/// background poller ticks every 250 ms, so 30 s allows many missed polls
/// while still failing closed quickly when sync is down.
pub const MAX_BADGE_STREAM_STALENESS_MS: i64 = 30_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BadgeStreamEvent {
    pub seq: i64,
    pub at: i64,
    pub kind: String,
    pub badge: BadgeId,
    pub payload: serde_json::Value,
}

/// Record a successful badge-stream sync at `now` (ms).
pub fn record_successful_sync(store: &DocketStore, now: i64) -> Result<()> {
    store.set_meta(LAST_SYNC_META_KEY, &now.to_string())
}

/// Last successful badge-stream sync time (ms), if any poll ever succeeded.
pub fn last_successful_sync(store: &DocketStore) -> Result<Option<i64>> {
    Ok(store
        .get_meta(LAST_SYNC_META_KEY)?
        .and_then(|raw| raw.trim().parse::<i64>().ok()))
}

/// Fail closed when the badge stream has never synced, its last successful
/// sync is older than [`MAX_BADGE_STREAM_STALENESS_MS`], or the recorded
/// sync time is in the future relative to `now` (clock skew / tampering).
pub fn require_fresh_sync(store: &DocketStore, now: i64) -> Result<()> {
    let Some(last) = last_successful_sync(store)? else {
        return Err(DocketError::BadgeUnavailable(
            "badge stream has never synced".into(),
        ));
    };
    let age = now.checked_sub(last);
    match age {
        Some(age) if (0..=MAX_BADGE_STREAM_STALENESS_MS).contains(&age) => Ok(()),
        _ => Err(DocketError::BadgeUnavailable(format!(
            "badge stream sync stale: last success {last}ms, now {now}ms"
        ))),
    }
}

fn current_seq(store: &DocketStore) -> Result<i64> {
    Ok(store
        .get_meta("badge_stream_seq")?
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0))
}

pub fn process_stream_event(
    store: &DocketStore,
    actor: &BadgeId,
    event: &BadgeStreamEvent,
    now: i64,
) -> Result<usize> {
    let revoked = match event.kind.as_str() {
        "badge.suspended" | "badge.retired" => store
            .revoke_claims_for_badge(actor, &event.badge, event.seq, &event.kind, now)?
            .len(),
        "door.revoked" => {
            let service = event.payload.get("service").and_then(|v| v.as_str());
            let right = event.payload.get("right").and_then(|v| v.as_str());
            if service == Some("docket") && (right.is_none() || right == Some("claim")) {
                store
                    .revoke_claims_for_badge(actor, &event.badge, event.seq, &event.kind, now)?
                    .len()
            } else {
                0
            }
        }
        _ => 0,
    };
    store.advance_meta_max("badge_stream_seq", event.seq)?;
    Ok(revoked)
}

pub async fn poll_once(
    client: &BadgeClient,
    store: &DocketStore,
    actor: &BadgeId,
    bearer_secret: &str,
    now: i64,
) -> Result<usize> {
    let after_seq = current_seq(store)?;
    let (events, next_seq) = client.stream(bearer_secret, after_seq, 200).await?;
    let mut total_revoke = 0usize;
    let mut final_seq = after_seq.max(next_seq);
    for event in &events {
        client.invalidate_badge(event.badge.as_str());
        total_revoke += process_stream_event(store, actor, event, now)?;
        final_seq = final_seq.max(event.seq);
    }
    store.advance_meta_max("badge_stream_seq", final_seq)?;
    record_successful_sync(store, now)?;
    Ok(total_revoke)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok<T>(result: Result<T>, ctx: &str) -> T {
        match result {
            Ok(value) => value,
            Err(err) => panic!("{ctx}: {err:?}"),
        }
    }

    fn store() -> DocketStore {
        ok(DocketStore::open_in_memory(), "store")
    }

    #[test]
    fn never_synced_fails_closed() {
        let store = store();
        assert_eq!(ok(last_successful_sync(&store), "last"), None);
        match require_fresh_sync(&store, 100_000) {
            Err(DocketError::BadgeUnavailable(msg)) => {
                assert!(msg.contains("never synced"), "{msg}");
            }
            other => panic!("expected BadgeUnavailable, got {:?}", other.map(|_| ())),
        }
    }

    #[test]
    fn fresh_then_stale_sync_boundaries() {
        let store = store();
        ok(record_successful_sync(&store, 100_000), "record");
        assert_eq!(ok(last_successful_sync(&store), "last"), Some(100_000));
        ok(require_fresh_sync(&store, 100_000), "same instant");
        let edge = 100_000 + MAX_BADGE_STREAM_STALENESS_MS;
        ok(require_fresh_sync(&store, edge), "at ceiling");
        match require_fresh_sync(&store, edge + 1) {
            Err(DocketError::BadgeUnavailable(msg)) => {
                assert!(msg.contains("stale"), "{msg}");
            }
            other => panic!("expected stale refusal, got {:?}", other.map(|_| ())),
        }
    }

    #[test]
    fn future_sync_timestamp_fails_closed() {
        let store = store();
        ok(record_successful_sync(&store, 100_000), "record");
        match require_fresh_sync(&store, 99_999) {
            Err(DocketError::BadgeUnavailable(_)) => {}
            other => panic!("expected refusal, got {:?}", other.map(|_| ())),
        }
    }

    #[test]
    fn later_success_replaces_earlier_timestamp() {
        let store = store();
        ok(record_successful_sync(&store, 100_000), "first");
        ok(record_successful_sync(&store, 200_000), "second");
        assert_eq!(ok(last_successful_sync(&store), "last"), Some(200_000));
        ok(require_fresh_sync(&store, 200_000), "fresh again");
    }

    #[test]
    fn badge_stream_seq_is_monotonic_against_lower_sequences() {
        let store = store();
        let actor = match BadgeId::parse("system") {
            Ok(b) => b,
            Err(e) => panic!("badge: {e}"),
        };
        let high = BadgeStreamEvent {
            seq: 50,
            at: 1_000,
            kind: "noop".to_owned(),
            badge: actor.clone(),
            payload: serde_json::Value::Null,
        };
        ok(process_stream_event(&store, &actor, &high, 1_000), "high");
        assert_eq!(ok(current_seq(&store), "seq 50"), 50);

        let low = BadgeStreamEvent {
            seq: 12,
            at: 1_100,
            kind: "noop".to_owned(),
            badge: actor.clone(),
            payload: serde_json::Value::Null,
        };
        ok(process_stream_event(&store, &actor, &low, 1_100), "low");
        assert_eq!(ok(current_seq(&store), "still 50"), 50);

        assert_eq!(
            ok(store.advance_meta_max("badge_stream_seq", 10), "advance 10"),
            50
        );
        assert_eq!(
            ok(store.advance_meta_max("badge_stream_seq", 75), "advance 75"),
            75
        );
    }
}
