//! Review worker: claims queued reviews from Postgres and runs them.

use std::time::Duration;

use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use tracing::{Instrument, error, info, warn};

use crate::review::{self, Outcome, ReviewError};
use crate::{AppState, db, fix};

const POLL: Duration = Duration::from_secs(2);
const HEARTBEAT: Duration = Duration::from_secs(20);
/// A running review with no heartbeat for this long goes back to the queue.
const STALE: Duration = Duration::from_secs(120);
const MAX_FIX_ATTEMPTS: i32 = 3;

pub async fn run(state: AppState, shutdown: CancellationToken) {
    if let Err(err) = std::fs::create_dir_all(&state.settings.work_dir) {
        error!(error = %err, "cannot create work dir");
        return;
    }
    let worker_id = format!(
        "{}-{}",
        std::env::var("HOSTNAME").unwrap_or_else(|_| "worker".into()),
        uuid::Uuid::new_v4().simple()
    );
    info!(worker = %worker_id, slots = state.settings.worker_concurrency, "worker started");

    let mut tasks = JoinSet::new();
    for slot in 0..state.settings.worker_concurrency {
        let state = state.clone();
        let shutdown = shutdown.clone();
        let id = format!("{worker_id}-{slot}");
        tasks.spawn(async move { slot_loop(state, id, shutdown).await });
    }
    tasks.spawn(reaper(state.clone(), shutdown.clone()));
    tasks.spawn(crate::models::refresh_loop(state.clone(), shutdown.clone()));
    tasks.spawn(crate::digest::run(state.clone(), shutdown.clone()));
    while tasks.join_next().await.is_some() {}
    info!("worker stopped");
}

async fn slot_loop(state: AppState, worker: String, shutdown: CancellationToken) {
    let limit = state.settings.max_per_installation;
    while !shutdown.is_cancelled() {
        // A person waits for the answer, so fix requests go before reviews.
        match db::claim_fix(&state.db, &worker, limit, STALE).await {
            Ok(Some(job)) => {
                let span = tracing::info_span!(
                    "fix",
                    comment = job.comment_id,
                    repo = %job.repo_full_name,
                    pr = job.pr_number,
                    attempt = job.attempts
                );
                process_fix(&state, &worker, job, &shutdown)
                    .instrument(span)
                    .await;
                continue;
            }
            Ok(None) => {}
            Err(err) => warn!(error = %err, "claim fix"),
        }
        let job = match db::claim_review(&state.db, &worker, limit).await {
            Ok(Some(job)) => job,
            Ok(None) => {
                idle(&shutdown).await;
                continue;
            }
            Err(err) => {
                warn!(error = %err, "claim review");
                idle(&shutdown).await;
                continue;
            }
        };
        let span = tracing::info_span!(
            "review",
            id = %job.id,
            repo = %job.repo_full_name,
            pr = job.pr_number,
            attempt = job.attempts
        );
        process(&state, &worker, job, &shutdown)
            .instrument(span)
            .await;
    }
}

async fn idle(shutdown: &CancellationToken) {
    tokio::select! {
        _ = tokio::time::sleep(POLL) => {}
        _ = shutdown.cancelled() => {}
    }
}

async fn process(state: &AppState, worker: &str, job: db::Job, shutdown: &CancellationToken) {
    info!("review started");

    // Cancelled on shutdown, or when the heartbeat finds the review taken
    // away from us (superseded by a new push, PR closed, or reaped).
    let cancel = shutdown.child_token();
    let heartbeat = {
        let (db, worker, id) = (state.db.clone(), worker.to_owned(), job.id);
        keep_lease(cancel.clone(), move || {
            let (db, worker) = (db.clone(), worker.clone());
            async move { db::heartbeat(&db, id, &worker).await }
        })
    };

    let result = review::execute(state, &job, worker, &cancel).await;
    heartbeat.abort();

    let outcome = match result {
        Ok(Outcome::Done {
            summary,
            agent,
            model,
            agent_ms,
            usage,
            assessment,
        }) => {
            info!("review succeeded");
            db::finish_review(
                &state.db,
                job.id,
                worker,
                &db::Finish {
                    status: "succeeded",
                    summary: Some(&summary),
                    agent: Some(agent.name()),
                    model: model.as_deref(),
                    agent_ms: Some(agent_ms),
                    input_tokens: usage.input_tokens,
                    cached_input_tokens: usage.cached_input_tokens,
                    output_tokens: usage.output_tokens,
                    assessment: Some(assessment),
                    ..Default::default()
                },
            )
            .await
        }
        Ok(Outcome::Skipped(reason)) => {
            info!(%reason, "review skipped");
            db::finish_review(
                &state.db,
                job.id,
                worker,
                &db::Finish {
                    status: "skipped",
                    summary: Some(&reason),
                    ..Default::default()
                },
            )
            .await
        }
        Err(ReviewError::Cancelled) if shutdown.is_cancelled() => {
            info!("review released for another worker");
            db::release_review(&state.db, job.id, worker).await
        }
        Err(ReviewError::Cancelled) => {
            info!("review cancelled");
            // Status is already final when another writer cancelled it.
            db::finish_review(
                &state.db,
                job.id,
                worker,
                &db::Finish {
                    status: "cancelled",
                    ..Default::default()
                },
            )
            .await
        }
        Err(ReviewError::Permanent(message)) => {
            warn!(%message, "review failed");
            db::finish_review(
                &state.db,
                job.id,
                worker,
                &db::Finish {
                    status: "failed",
                    summary: None,
                    error: Some(&message),
                    ..Default::default()
                },
            )
            .await
        }
        Err(ReviewError::Retry(err)) => {
            let message = format!("{err:#}");
            if job.attempts < job.max_attempts {
                let delay = backoff(job.attempts);
                warn!(error = %message, ?delay, "review failed; will retry");
                db::retry_review(&state.db, job.id, worker, &message, delay).await
            } else {
                error!(error = %message, "review failed; no attempts left");
                db::finish_review(
                    &state.db,
                    job.id,
                    worker,
                    &db::Finish {
                        status: "failed",
                        summary: None,
                        error: Some(&message),
                        ..Default::default()
                    },
                )
                .await
            }
        }
    };
    if let Err(err) = outcome {
        error!(error = %err, "save review state");
    }
    // The agent has stopped. A review that another writer finished, such as a
    // dashboard cancel, can now be retried.
    if let Err(err) = db::release_lock(&state.db, job.id, worker).await {
        warn!(error = %err, "release review lease");
    }
}

/// Refreshes a lease until `cancel` fires. Fires it when the lease is lost.
fn keep_lease<F, R>(cancel: CancellationToken, refresh: F) -> tokio::task::JoinHandle<()>
where
    F: Fn() -> R + Send + 'static,
    R: Future<Output = sqlx::Result<bool>> + Send,
{
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = tokio::time::sleep(HEARTBEAT) => {}
                _ = cancel.cancelled() => return,
            }
            match refresh().await {
                Ok(true) => {}
                Ok(false) => {
                    cancel.cancel();
                    return;
                }
                Err(err) => warn!(error = %err, "heartbeat"),
            }
        }
    })
}

async fn process_fix(
    state: &AppState,
    worker: &str,
    job: db::FixJob,
    shutdown: &CancellationToken,
) {
    let cancel = shutdown.child_token();
    let heartbeat = {
        let (db, worker, id) = (state.db.clone(), worker.to_owned(), job.comment_id);
        keep_lease(cancel.clone(), move || {
            let (db, worker) = (db.clone(), worker.clone());
            async move { db::extend_fix(&db, id, &worker, STALE).await }
        })
    };
    // More attempts than allowed means that earlier workers died.
    let result = if job.attempts > MAX_FIX_ATTEMPTS {
        Err(ReviewError::Permanent("worker lost".into()))
    } else {
        fix::execute(state, &job, &cancel).await
    };
    heartbeat.abort();

    let requeue = async |delay, count_attempt| {
        db::retry_fix(&state.db, job.comment_id, worker, delay, count_attempt)
            .await
            .unwrap_or_else(|err| error!(error = %err, "requeue fix"));
    };
    let reply = match result {
        Ok(reply) => reply,
        Err(ReviewError::Cancelled) => {
            info!("fix released");
            return requeue(Duration::ZERO, false).await;
        }
        Err(ReviewError::Retry(err)) if job.attempts < MAX_FIX_ATTEMPTS => {
            warn!(error = format!("{err:#}"), "fix failed; will retry");
            return requeue(backoff(job.attempts), true).await;
        }
        Err(err) => {
            warn!(error = format!("{err:#}"), "fix failed");
            Some("CroCode could not write the code. Fix this finding by hand, or send the command again.".into())
        }
    };
    match db::finish_fix(&state.db, job.comment_id, worker).await {
        Ok(true) => {}
        Ok(false) => return,
        Err(err) => return error!(error = %err, "finish fix"),
    }
    let Some(reply) = reply else { return };
    let sent = async {
        state
            .github
            .repo_client(job.installation_id, job.repo_id, &job.repo_full_name)
            .await?
            .reply(i64::from(job.pr_number), job.comment_id, &reply)
            .await
    };
    match sent.await {
        Ok(()) => info!("fix request answered"),
        Err(err) => warn!(error = %err, "reply to fix request"),
    }
}

/// 30 s, 60 s, 120 s, … up to 10 minutes.
fn backoff(attempt: i32) -> Duration {
    let exp = attempt.clamp(1, 6) as u32 - 1;
    Duration::from_secs((30u64 << exp).min(600))
}

async fn reaper(state: AppState, shutdown: CancellationToken) {
    loop {
        match db::requeue_stale(&state.db, STALE).await {
            Ok(0) => {}
            Ok(n) => warn!(count = n, "requeued stale reviews"),
            Err(err) => warn!(error = %err, "requeue stale reviews"),
        }
        if let Err(err) = db::prune_deliveries(&state.db).await {
            warn!(error = %err, "prune webhook deliveries");
        }
        match db::prune_reviews(&state.db).await {
            Ok(0) => {}
            Ok(n) => info!(count = n, "pruned reviews"),
            Err(err) => warn!(error = %err, "prune reviews"),
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(60)) => {}
            _ = shutdown.cancelled() => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_caps() {
        assert_eq!(backoff(1), Duration::from_secs(30));
        assert_eq!(backoff(2), Duration::from_secs(60));
        assert_eq!(backoff(10), Duration::from_secs(600));
        assert_eq!(backoff(0), Duration::from_secs(30));
    }
}
