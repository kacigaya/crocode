//! One review: fetch, run the agent, validate, publish.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, anyhow};
use crocode_core::config::{CONFIG_PATH, RepoConfig};
use crocode_core::diff::FileDiff;
use crocode_core::finding::{self, Category, Finding, Severity, ValidationOptions};
use crocode_core::prompt::{self, CiCheck, CiState, PromptFile};
use serde::Serialize;
use serde_json::json;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::agents::{self, Agent, RESULT_FILE, valid_model};
use crate::github::{NewComment, NewReview, PullFile, RepoClient, status_code};
use crate::sandbox::RunError;
use crate::settings::{FallbackAgent, Settings};
use crate::{AppState, db};

const GIT_TIMEOUT: Duration = Duration::from_secs(300);
/// Larger patches are not stored for the dashboard diff view.
const MAX_STORED_PATCH: usize = 256 * 1024;

pub enum Outcome {
    Done {
        summary: String,
        agent: Agent,
        /// The model the agent reported, else the requested model.
        model: Option<String>,
        /// Time in agent processes, including a fallback run.
        agent_ms: i64,
        usage: agents::Usage,
        assessment: serde_json::Value,
    },
    Skipped(String),
}

#[derive(Debug, thiserror::Error)]
pub enum ReviewError {
    #[error("cancelled")]
    Cancelled,
    /// Retrying will not help, such as a bad `.crocode.yml`.
    #[error("{0}")]
    Permanent(String),
    #[error(transparent)]
    Retry(#[from] anyhow::Error),
}

impl From<sqlx::Error> for ReviewError {
    fn from(err: sqlx::Error) -> Self {
        Self::Retry(err.into())
    }
}

fn skip(reason: impl Into<String>) -> Result<Outcome, ReviewError> {
    Ok(Outcome::Skipped(reason.into()))
}

pub async fn execute(
    state: &AppState,
    job: &db::Job,
    worker: &str,
    cancel: &CancellationToken,
) -> Result<Outcome, ReviewError> {
    let settings = &state.settings;
    let Some(installation) = db::installation(&state.db, job.installation_id).await? else {
        return Err(ReviewError::Permanent("installation not found".into()));
    };
    if installation.suspended || !installation.enabled {
        return skip("reviews are disabled for this installation");
    }

    let gh = state
        .github
        .repo_client(job.installation_id, job.repo_id, &job.repo_full_name)
        .await?;
    let number = i64::from(job.pr_number);
    let pull = gh.pull(number).await?;
    if pull.state != "open" {
        return skip("pull request is closed");
    }
    if pull.head.sha != job.head_sha {
        return skip("a newer commit replaced this one");
    }

    // Config comes from the base commit so the pull request cannot change it.
    let config = match gh.file_text(CONFIG_PATH, &pull.base.sha).await? {
        Some(text) => {
            RepoConfig::parse(&text).map_err(|e| ReviewError::Permanent(e.to_string()))?
        }
        None => RepoConfig::default(),
    };
    if !config.enabled {
        return skip(format!("disabled in {CONFIG_PATH}"));
    }
    if pull.draft == Some(true) && !config.review_drafts && !job.requested {
        return skip("draft pull request");
    }

    let (agent, model) = select_agent(settings, &config, &installation)?;

    let files = gh.files(number, config.max_files).await?;
    if files.len() > config.max_files {
        return skip(format!(
            "too many changed files (more than {})",
            config.max_files
        ));
    }
    let ignore = config
        .ignore_set()
        .map_err(|e| ReviewError::Permanent(e.to_string()))?;
    let (reviewed, coverage) = select_files(&files, |path| ignore.is_match(path));
    if reviewed.is_empty() {
        return skip("no reviewable changes");
    }
    let changed: u64 = reviewed.iter().map(|f| f.additions + f.deletions).sum();
    if changed > config.max_changed_lines as u64 {
        return skip(format!(
            "too many changed lines ({changed} > {})",
            config.max_changed_lines
        ));
    }
    if gh.size_kb().await? > settings.max_repo_size_mb * 1024 {
        return skip("repository is larger than the configured limit");
    }

    let diffs: HashMap<String, FileDiff> = reviewed
        .iter()
        .map(|f| {
            let patch = f.patch.as_deref().unwrap_or_default();
            (f.filename.clone(), FileDiff::parse(&f.filename, patch))
        })
        .collect();

    let work = WorkDir::create(&settings.work_dir, &job.id.to_string()).await?;
    let repo_dir = work.path.join("repo");
    let input_dir = work.path.join("input");
    let output_dir = work.path.join("output");
    for dir in [&input_dir, &output_dir] {
        tokio::fs::create_dir_all(dir)
            .await
            .context("create job dir")?;
    }
    if !checkout(state, &gh, number, &job.head_sha, &repo_dir, cancel).await? {
        return skip("a newer commit replaced this one");
    }
    // The sandbox user must be able to write the output dir.
    set_mode(&output_dir, 0o777).await?;

    // Static analysis runs first. The agent gets its results as hints. A
    // failed scan is recorded and the review goes on without hints.
    let mut sast_status = "disabled";
    let sast_hints = if settings.sast && config.sast {
        let outcome = crate::sast::scan(
            settings,
            crate::sast::Dirs {
                name: format!("crocode-sast-{}", job.id.simple()),
                repo: &repo_dir,
                input: &input_dir,
                output: &output_dir,
            },
            &diffs,
            cancel,
        )
        .await
        .map_err(|err| match err {
            RunError::Cancelled => ReviewError::Cancelled,
            other => ReviewError::Retry(anyhow!(other)),
        })?;
        let status = outcome.status();
        sast_status = status;
        let hints = match outcome {
            crate::sast::Outcome::Completed { hints, .. } => Some(hints),
            crate::sast::Outcome::Failed(_) => None,
        };
        let rows = hints.as_deref().unwrap_or_default();
        // A lost lease means another worker or a cancel took the review.
        if !db::store_sast(&state.db, job.id, worker, status, rows).await? {
            return Err(ReviewError::Cancelled);
        }
        hints
    } else {
        None
    };

    let prompt_files: Vec<PromptFile<'_>> = reviewed
        .iter()
        .map(|f| PromptFile {
            path: &f.filename,
            patch: f.patch.as_deref().unwrap_or_default(),
        })
        .collect();
    let boundary = uuid::Uuid::new_v4().simple().to_string();
    let ci = ci_checks(state, job).await;
    let text = prompt::build(
        &prompt::PullRequest {
            repo: &job.repo_full_name,
            number: number as u64,
            title: &pull.title,
            body: pull.body.as_deref().unwrap_or_default(),
            base_ref: &pull.base.name,
            head_sha: &job.head_sha,
        },
        &prompt_files,
        config.instructions.as_deref(),
        sast_hints.as_deref(),
        ci.as_deref().unwrap_or_default(),
        &boundary,
    );
    let AgentRun {
        review: agent_review,
        agent,
        model,
        agent_ms,
        usage,
    } = run_agent(
        state,
        AgentRequest {
            review: Some((job.id, worker)),
            agent,
            model,
            work_dir: &work.path,
            name: format!("crocode-{}", job.id.simple()),
            prompt: text,
            token: gh.token(),
        },
        cancel,
    )
    .await?;

    let validated = finding::validate(
        agent_review,
        &diffs,
        &ValidationOptions {
            min_severity: config.min_severity,
            max_inline: config.max_comments,
            // Only reviewed paths reach this. Checkout turns symlinks into plain files.
            source: &|path| std::fs::read_to_string(repo_dir.join(path)).ok(),
        },
    );
    // CI often finishes while the agent runs, so the report reads it again.
    let ci = ci_checks(state, job).await;
    let summary = assessment_summary(&validated, &coverage, sast_status, ci.as_deref());
    let verdict = assess(&validated, &coverage, sast_status);
    let assessment = json!(Assessment {
        gaps: gaps(&validated, &coverage, sast_status),
        files_included: coverage.included,
        files_total: coverage.total,
        ci: ci.as_deref().map(CiCounts::new),
        confidence: validated.confidence,
    });
    let seen = db::published_fingerprints(&state.db, job.repo_id, number, job.id).await?;
    // Findings that an earlier attempt of this review posted keep their rows.
    let own = db::review_published_fingerprints(&state.db, job.id).await?;
    let (new, repeated): (Vec<Finding>, Vec<Finding>) = validated
        .findings
        .iter()
        .filter(|f| !own.contains(&f.fingerprint))
        .cloned()
        .partition(|f| !seen.contains(&f.fingerprint));
    info!(
        review = %job.id,
        new = new.len(),
        repeated = repeated.len(),
        dropped = validated.dropped,
        "agent finished"
    );

    // Store first, unpublished. The posted findings are marked in the same
    // transaction that saves the GitHub review ID, so the record never guesses.
    let rows: Vec<db::NewFinding<'_>> = validated
        .findings
        .iter()
        .map(|f| db::NewFinding {
            fingerprint: &f.fingerprint,
            path: &f.path,
            start_line: f.start_line,
            line: f.line,
            severity: f.severity.as_str(),
            category: f.category.as_str(),
            title: &f.title,
            body: &f.body,
            suggestion: f.suggestion.as_deref(),
            published: false,
        })
        .collect();
    let finding_paths: HashSet<&str> = rows.iter().map(|f| f.path).collect();
    let patches: Vec<(&str, &str)> = reviewed
        .iter()
        .filter(|f| finding_paths.contains(f.filename.as_str()))
        .filter_map(|f| Some((f.filename.as_str(), f.patch.as_deref()?)))
        .filter(|(_, patch)| patch.len() <= MAX_STORED_PATCH)
        .collect();
    db::insert_findings(&state.db, job.id, job.repo_id, number, &rows, &patches).await?;

    // A review is posted at most once, even across retries.
    if job.github_review_id.is_none() {
        // A dashboard cancel or a newer push may have taken the review away
        // after the last heartbeat.
        if !db::heartbeat(&state.db, job.id, worker).await? {
            return Err(ReviewError::Cancelled);
        }
        let report = Report {
            summary: &summary,
            verdict,
            repeated: repeated.len(),
            agent,
            repo: &gh.repo,
            head_sha: &job.head_sha,
        };
        let review_id = publish(
            &gh,
            number,
            &report,
            &new,
            settings.github_app_slug.as_deref(),
        )
        .await?;
        let fingerprints: Vec<&str> = new.iter().map(|f| f.fingerprint.as_str()).collect();
        db::mark_published(&state.db, job.id, review_id, &fingerprints).await?;
    }

    let summary = if new.is_empty() {
        format!("{summary}\n\n#### New findings\n\n- No new findings.")
    } else {
        summary
    };
    Ok(Outcome::Done {
        summary,
        agent,
        model: usage.model.clone().or(model),
        agent_ms,
        usage,
        assessment,
    })
}

/// Agent and model for a repository.
pub(crate) fn select_agent(
    settings: &Settings,
    config: &RepoConfig,
    installation: &db::Installation,
) -> Result<(Agent, Option<String>), ReviewError> {
    // Repository config wins over installation settings, which win over the
    // server default. A repository agent choice also resets the model.
    let (agent_name, model) = match config.agent.as_deref() {
        Some(agent) => (Some(agent), config.model.clone()),
        None => (
            installation.agent.as_deref(),
            config.model.clone().or(installation.model.clone()),
        ),
    };
    let agent = match agent_name {
        Some(name) => name
            .parse::<Agent>()
            .map_err(|e| ReviewError::Permanent(e.to_string()))?,
        None => settings.default_agent,
    };
    if !settings.agents.contains(&agent) {
        return Err(ReviewError::Permanent(format!(
            "agent {} is not enabled on this server",
            agent.name()
        )));
    }
    if model.as_deref().is_some_and(|m| !valid_model(m)) {
        return Err(ReviewError::Permanent("invalid model name".into()));
    }
    Ok((agent, model))
}

pub(crate) struct AgentRequest<'a> {
    /// Review ID and worker. The review row records the agent.
    pub review: Option<(uuid::Uuid, &'a str)>,
    pub agent: Agent,
    pub model: Option<String>,
    pub work_dir: &'a Path,
    pub name: String,
    pub prompt: String,
    /// Redacted from the agent output.
    pub token: &'a str,
}

pub(crate) struct AgentRun {
    pub review: finding::AgentReview,
    pub agent: Agent,
    pub model: Option<String>,
    pub agent_ms: i64,
    pub usage: agents::Usage,
}

/// Runs the agent, and the fallback agent when the first one hits its limit.
pub(crate) async fn run_agent(
    state: &AppState,
    request: AgentRequest<'_>,
    cancel: &CancellationToken,
) -> Result<AgentRun, ReviewError> {
    let settings = &state.settings;
    let AgentRequest {
        review: row,
        mut agent,
        mut model,
        work_dir,
        name,
        prompt,
        token,
    } = request;
    let mut fallback_used = false;
    let mut agent_ms: i64 = 0;
    let mut usage = agents::Usage::default();
    let review = loop {
        if cancel.is_cancelled() {
            return Err(ReviewError::Cancelled);
        }
        // Keep token snapshots and refreshes under one lock across workers.
        let _auth_lock = if agent == Agent::Codex {
            if let Some(directory) = &settings.codex_auth_dir {
                Some(lock_codex_auth(&state.db, directory, cancel).await?)
            } else {
                None
            }
        } else {
            None
        };
        if let Some((id, worker)) = row {
            db::set_review_agent(&state.db, id, worker, agent.name(), model.as_deref()).await?;
        }
        info!(run = %name, agent = agent.name(), "agent started");
        let attempt = crate::runner::run(
            settings,
            crate::runner::Request {
                agent,
                model: model.as_deref(),
                work_dir,
                name: name.clone(),
                prompt: prompt.clone(),
                secrets: vec![token.to_owned()],
            },
            cancel,
        )
        .await
        .map_err(|err| match err {
            RunError::Cancelled => ReviewError::Cancelled,
            other => ReviewError::Retry(anyhow!(other)),
        })?;
        agent_ms = agent_ms.saturating_add(attempt.duration_ms);
        usage.add(attempt.usage);
        info!(run = %name, agent = agent.name(),
            turns = attempt.telemetry.turns,
            api_duration_ms = attempt.telemetry.api_duration_ms,
            permission_denials = attempt.telemetry.permission_denials,
            "agent activity");
        let stdout = attempt.stdout;
        let stderr = attempt.stderr;
        match attempt.review {
            Ok(review) => break review,
            Err(err) => {
                if let Some(next) = fallback_for_limit(
                    agent,
                    settings.fallback_agent,
                    fallback_used,
                    &stdout,
                    &stderr,
                ) {
                    warn!(run = %name, agent = agent.name(), fallback = next.name(),
                        "agent usage limit reached; starting fallback");
                    agent = next;
                    model = None;
                    fallback_used = true;
                    // A partial result from the first agent must not be read by the fallback.
                    match tokio::fs::remove_file(work_dir.join("output").join(RESULT_FILE)).await {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(ReviewError::Retry(error.into())),
                    }
                    continue;
                }
                let tail: String = stderr
                    .chars()
                    .rev()
                    .take(500)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                return Err(ReviewError::Retry(anyhow!(
                    "{err:#} (exit ok: {}; stderr: {tail})",
                    attempt.success
                )));
            }
        }
    };
    Ok(AgentRun {
        review,
        agent,
        model,
        agent_ms,
        usage,
    })
}

#[derive(Debug, Default, PartialEq)]
struct Coverage {
    total: usize,
    included: usize,
    ignored: usize,
    removed: usize,
    unavailable: usize,
}

/// Check runs of the head commit. `None` when GitHub refuses the read, such
/// as an App without the Checks permission.
async fn ci_checks(state: &AppState, job: &db::Job) -> Option<Vec<CiCheck>> {
    state
        .github
        .check_runs(
            job.installation_id,
            job.repo_id,
            &job.repo_full_name,
            &job.head_sha,
        )
        .await
        .inspect_err(|err| info!(review = %job.id, error = %err, "check runs unavailable"))
        .ok()
}

fn ci_row(ci: Option<&[CiCheck]>) -> String {
    let Some(checks) = ci else {
        return "⚪ Unknown | CroCode could not read the check runs. \
                Give the GitHub App read-only **Checks** access."
            .into();
    };
    let named = |state: CiState| {
        let names: Vec<&str> = checks
            .iter()
            .filter(|c| c.state == state)
            .map(|c| c.name.as_str())
            .collect();
        let shown: Vec<String> = names.iter().take(10).map(|n| format!("`{n}`")).collect();
        let more = match names.len() - shown.len() {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        (names.len(), format!("{}{more}", shown.join(", ")))
    };
    let total = count(checks.len(), "check run");
    match (named(CiState::Failed), named(CiState::Running)) {
        _ if checks.is_empty() => "⚪ Not run | No check runs on the head commit.".into(),
        ((0, _), (0, _)) => format!("🟢 Passed | {total} passed on the head commit."),
        ((0, _), (n, names)) => format!("🟡 Running | {n} of {total} not finished: {names}."),
        ((n, names), _) => format!("🔴 Failed | {n} of {total} failed: {names}."),
    }
}

fn select_files(files: &[PullFile], ignored: impl Fn(&str) -> bool) -> (Vec<&PullFile>, Coverage) {
    let mut coverage = Coverage {
        total: files.len(),
        ..Default::default()
    };
    let mut included = Vec::new();
    for f in files {
        if ignored(&f.filename) {
            coverage.ignored += 1;
        } else if f.status == "removed" {
            coverage.removed += 1;
        } else if f.patch.is_none() || finding::normalize_path(&f.filename).is_none() {
            coverage.unavailable += 1;
        } else {
            included.push(f);
        }
    }
    coverage.included = included.len();
    (included, coverage)
}

#[derive(Debug)]
pub struct Verdict {
    emoji: &'static str,
    icon: &'static str,
    label: &'static str,
    recommendation: String,
    files: String,
}

fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

#[derive(Debug, Serialize)]
struct Assessment {
    gaps: Vec<String>,
    files_included: usize,
    files_total: usize,
    ci: Option<CiCounts>,
    confidence: Option<u8>,
}

#[derive(Debug, Serialize)]
struct CiCounts {
    passed: usize,
    failed: usize,
    running: usize,
}

impl CiCounts {
    fn new(checks: &[CiCheck]) -> Self {
        let count = |state| checks.iter().filter(|c| c.state == state).count();
        Self {
            passed: count(CiState::Passed),
            failed: count(CiState::Failed),
            running: count(CiState::Running),
        }
    }
}

fn gaps(review: &finding::Validated, coverage: &Coverage, sast_status: &str) -> Vec<String> {
    let mut gaps = Vec::new();
    let scan_gap = match sast_status {
        "completed" => None,
        "partial" => Some("OpenGrep scanned only part of the change"),
        "failed" => Some("OpenGrep failed"),
        "timed_out" => Some("OpenGrep timed out"),
        "disabled" => Some("OpenGrep is disabled"),
        _ => Some("OpenGrep status unknown"),
    };
    gaps.extend(scan_gap.map(String::from));
    if coverage.unavailable > 0 {
        gaps.push(format!(
            "{} without a usable patch or path",
            count(coverage.unavailable, "file")
        ));
    }
    if coverage.removed > 0 {
        gaps.push(format!(
            "{} deleted and not reviewed",
            count(coverage.removed, "file")
        ));
    }
    if review.dropped > 0 {
        gaps.push(format!(
            "{} filtered out",
            count(review.dropped, "agent finding")
        ));
    }
    gaps
}

fn assess(review: &finding::Validated, coverage: &Coverage, sast_status: &str) -> Verdict {
    let gaps = gaps(review, coverage, sast_status);
    let manual = format!("Review these gaps manually: {}.", gaps.join("; "));
    let (emoji, icon, label, recommendation) = match review.findings.first() {
        Some(top) => (
            "🟠",
            top.severity.as_str(),
            "Findings to resolve",
            if gaps.is_empty() {
                "Resolve the reported findings before merge.".to_owned()
            } else {
                format!("Resolve the reported findings before merge. {manual}")
            },
        ),
        None if !gaps.is_empty() => ("🟡", "medium", "Manual review needed", manual),
        None => (
            "🟢",
            "passed",
            "No findings",
            "No defects found in the reviewed files.".to_owned(),
        ),
    };
    Verdict {
        emoji,
        icon,
        label,
        recommendation,
        files: format!("{}/{} files", coverage.included, coverage.total),
    }
}

fn assessment_summary(
    review: &finding::Validated,
    coverage: &Coverage,
    sast_status: &str,
    ci: Option<&[CiCheck]>,
) -> String {
    let Verdict {
        emoji,
        label,
        recommendation,
        ..
    } = assess(review, coverage, sast_status);
    let (scan_status, scan_detail) = match sast_status {
        "completed" => (
            "🟢 Completed",
            "The agent got results on added lines as hints.",
        ),
        "partial" => ("🟡 Partial", "Some rules or files could not be scanned."),
        "failed" => ("🔴 Failed", "No usable scan results were available."),
        "timed_out" => ("🟡 Timed out", "No usable scan results were available."),
        "disabled" => ("⚪ Not run", "Static analysis is disabled."),
        _ => ("⚪ Unknown", "Status not reported."),
    };
    let Coverage {
        total,
        included,
        ignored,
        removed,
        unavailable,
    } = coverage;
    let coverage_status = if *unavailable > 0 || *removed > 0 {
        "🟡 Incomplete"
    } else {
        "🟢 Eligible files included"
    };
    let mut file_detail = format!("{included}/{total} files sent to the agent.");
    for (n, text) in [
        (*ignored, "ignored by configuration."),
        (*removed, "deleted and not sent."),
        (*unavailable, "without a usable patch or path."),
    ] {
        if n > 0 {
            file_detail.push_str(&format!(" {n} {text}"));
        }
    }
    format!(
        "{}\n\n#### Worker checks\n\n\
         | Check | Status | Result |\n\
         | --- | --- | --- |\n\
         | OpenGrep | {scan_status} | {scan_detail} |\n\
         | File coverage | {coverage_status} | {file_detail} |\n\
         | CI checks | {} |\n\n\
         #### Merge recommendation\n\n\
         > **{emoji} {label}**\n\
         >\n\
         > {recommendation}\n\n\
         You decide whether to merge. This review does not prove the PR is safe.",
        review.summary,
        ci_row(ci)
    )
}

async fn lock_codex_auth<'a>(
    database: &'a db::Db,
    directory: &Path,
    cancel: &CancellationToken,
) -> Result<sqlx::Transaction<'a, sqlx::Postgres>, ReviewError> {
    let mut transaction = database.begin().await?;
    tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(ReviewError::Cancelled),
        result = sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("crocode:codex-auth:{}", directory.display()))
            .execute(&mut *transaction) => { result?; }
    }
    Ok(transaction)
}

fn fallback_for_limit(
    agent: Agent,
    fallback: Option<FallbackAgent>,
    fallback_used: bool,
    stdout: &str,
    stderr: &str,
) -> Option<Agent> {
    if fallback_used {
        return None;
    }
    let fallback = match fallback? {
        FallbackAgent::Fixed(next) if next != agent => next,
        FallbackAgent::Auto => match agent {
            Agent::Claude => Agent::Codex,
            Agent::Codex => Agent::Claude,
            Agent::OpenCode => return None,
        },
        FallbackAgent::Fixed(_) => return None,
    };
    let limited = [stdout, stderr].iter().any(|text| {
        let text = text.to_ascii_lowercase();
        [
            "you've hit your",
            "usage limit",
            "rate limit",
            "rate_limit",
            "insufficient_quota",
        ]
        .iter()
        .any(|marker| text.contains(marker))
    });
    limited.then_some(fallback)
}

async fn publish(
    gh: &RepoClient,
    number: i64,
    report: &Report<'_>,
    findings: &[Finding],
    slug: Option<&str>,
) -> anyhow::Result<i64> {
    let comments: Vec<NewComment> = findings
        .iter()
        .filter(|f| f.inline)
        .map(|f| NewComment {
            path: f.path.clone(),
            line: f.line,
            side: "RIGHT",
            start_line: f.start_line,
            start_side: f.start_line.map(|_| "RIGHT"),
            body: comment_body(f, slug),
        })
        .collect();
    let mut review = NewReview {
        commit_id: report.head_sha.to_owned(),
        body: review_body(report, findings, false),
        event: "COMMENT",
        comments,
    };
    match gh.create_review(number, &review).await {
        Ok(id) => Ok(id),
        // GitHub rejects the whole review when one line is not in the diff.
        // Fall back to a review that lists every finding in its body.
        Err(err) if status_code(&err) == Some(422) && !review.comments.is_empty() => {
            warn!(error = %err, "inline comments rejected; posting summary only");
            review.comments.clear();
            review.body = review_body(report, findings, true);
            Ok(gh.create_review(number, &review).await?)
        }
        Err(err) => Err(err.into()),
    }
}

const ICON_BASE: &str = "https://kacigaya.github.io/crocode/icons";

const SEVERITIES: [Severity; 5] = [
    Severity::Critical,
    Severity::High,
    Severity::Medium,
    Severity::Low,
    Severity::Info,
];

const STATUS_ICONS: [(&str, &str); 10] = [
    ("🟢 Passed", "passed"),
    ("🟡 Running", "partial"),
    ("🟢 Completed", "passed"),
    ("🟡 Partial", "partial"),
    ("🔴 Failed", "failed"),
    ("🟡 Timed out", "timeout"),
    ("⚪ Not run", "skipped"),
    ("⚪ Unknown", "info"),
    ("🟡 Incomplete", "partial"),
    ("🟢 Eligible files included", "passed"),
];

fn icon(name: &str) -> String {
    image(name, 16, "")
}

fn image(name: &str, width: u8, alt: &str) -> String {
    format!(r#"<img src="{ICON_BASE}/{name}.svg" width="{width}" align="absmiddle" alt="{alt}">"#)
}

/// Marks that have a white `-dark` twin for GitHub's dark theme.
const DARK_TWINS: [&str; 5] = ["codex", "bun", "cargo", "nuget", "osv"];

fn logo(name: &str, width: u8, alt: &str) -> String {
    let img = image(name, width, alt);
    if DARK_TWINS.contains(&name) {
        format!(
            r#"<picture><source media="(prefers-color-scheme: dark)" srcset="{ICON_BASE}/{name}-dark.svg">{img}</picture>"#
        )
    } else {
        img
    }
}

/// Package manager of a manifest or lockfile path: logo file name and label.
fn ecosystem(path: &str) -> Option<(&'static str, &'static str)> {
    let file = path.rsplit('/').next().unwrap_or(path);
    Some(match file {
        "package.json" | "package-lock.json" | "npm-shrinkwrap.json" => ("npm", "npm"),
        "pnpm-lock.yaml" => ("pnpm", "pnpm"),
        "yarn.lock" => ("yarn", "Yarn"),
        "bun.lock" | "bun.lockb" => ("bun", "Bun"),
        "Cargo.toml" | "Cargo.lock" => ("cargo", "Cargo"),
        "pyproject.toml" | "poetry.lock" | "uv.lock" | "Pipfile" | "Pipfile.lock" => {
            ("pypi", "PyPI")
        }
        "go.mod" | "go.sum" => ("go", "Go"),
        "Gemfile" | "Gemfile.lock" => ("rubygems", "RubyGems"),
        "pom.xml" => ("maven", "Maven"),
        "packages.lock.json" => ("nuget", "NuGet"),
        _ if file.starts_with("requirements") && file.ends_with(".txt") => ("pypi", "PyPI"),
        _ if file.ends_with(".csproj") => ("nuget", "NuGet"),
        _ => return None,
    })
}

fn confidence_bar(score: u8) -> String {
    let step = (u16::from(score.min(100)) + 5) / 10 * 10;
    format!(r#"<img src="{ICON_BASE}/confidence-{step}.svg" width="60" align="absmiddle" alt="">"#)
}

/// Splits `**Confidence:** N/100 (agent estimate). reason` into score and reason.
fn parse_confidence(text: &str) -> Option<(u8, &str)> {
    let (score, reason) = text
        .strip_prefix("**Confidence:** ")?
        .split_once("/100 (agent estimate). ")?;
    Some((score.parse().ok().filter(|s| *s <= 100)?, reason))
}

fn finding_markdown(f: &Finding, link: Option<&str>) -> String {
    let (text, confidence) = match f.body.rsplit_once("\n\n**Confidence:** ") {
        Some((text, tail)) => (text, Some(format!("**Confidence:** {tail}"))),
        None => (f.body.as_str(), None),
    };
    let parsed = confidence.as_deref().and_then(parse_confidence);
    let mut out = format!(
        "{} **{}** · ",
        icon(f.severity.as_str()),
        severity_word(f.severity)
    );
    if f.category != Category::Other {
        out.push_str(&format!("{} ", icon(f.category.as_str())));
    }
    out.push_str(f.category.as_str());
    if let Some((name, label)) = ecosystem(&f.path) {
        out.push_str(&format!(" · {} {label}", logo(name, 16, "")));
    }
    if text.contains("https://osv.dev/") {
        out.push_str(&format!(" · {}", logo("osv", 44, "OSV")));
    }
    if let Some((score, _)) = parsed {
        out.push_str(&format!(
            " · {} **{score}**/100 confidence",
            confidence_bar(score)
        ));
    }
    out.push_str(&format!("\n\n**{}**\n\n", f.title));
    if let Some(link) = link {
        out.push_str(&format!("{link}\n\n"));
    }
    out.push_str(text);
    match (parsed, &confidence) {
        (Some((_, reason)), _) => out.push_str(&format!("\n\n> {reason}")),
        (None, Some(confidence)) => out.push_str(&format!("\n\n{confidence}")),
        (None, None) => {}
    }
    out
}

fn agent_logo(agent: Agent) -> String {
    logo(agent.name(), 16, "")
}

fn severity_word(s: Severity) -> &'static str {
    match s {
        Severity::Critical => "Critical",
        Severity::High => "High",
        Severity::Medium => "Medium",
        Severity::Low => "Low",
        Severity::Info => "Info",
    }
}

/// Fence that is longer than any backtick run in `text`.
fn fence(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(longest.max(2) + 1)
}

pub fn comment_body(f: &Finding, slug: Option<&str>) -> String {
    let code = code_block(f.suggestion.as_deref(), f.fix.as_deref(), slug);
    finding_markdown(f, None) + &code
}

/// End of a finding comment that `parse_suggestion` or `parse_fix` reads.
/// Empty when there is no code.
pub fn code_block(suggestion: Option<&str>, fix: Option<&str>, slug: Option<&str>) -> String {
    let (noun, kind, code) = match (suggestion, fix) {
        (Some(code), _) => ("suggestion", "suggestion", code.trim_end_matches('\n')),
        (None, Some(code)) => ("fix", "diff", code),
        (None, None) => return String::new(),
    };
    let hint = slug.map_or_else(String::new, |slug| {
        format!("\n\n<sub>Reply `@{slug} apply` to commit this {noun}.</sub>")
    });
    let fence = fence(code);
    format!("{hint}\n\n{fence}{kind}\n{code}\n{fence}")
}

/// Lines of the fenced `kind` block that ends a `comment_body`.
fn trailing_block<'a>(body: &'a str, kind: &str) -> Option<Vec<&'a str>> {
    let lines: Vec<&str> = body.lines().collect();
    let (close, before) = lines.split_last()?;
    if close.len() < 3 || !close.bytes().all(|b| b == b'`') {
        return None;
    }
    // The fence outlasts every backtick run in the block, so the last line
    // that starts with it opens the block. Agent text cannot stand in for it.
    let start = before.iter().rposition(|l| l.starts_with(close))?;
    (before[start] == format!("{close}{kind}")).then(|| before[start + 1..].to_vec())
}

/// Lines of the suggestion block that ends a `comment_body`. An empty list
/// deletes the commented lines.
pub fn parse_suggestion(body: &str) -> Option<Vec<&str>> {
    trailing_block(body, "suggestion")
}

/// Lines of the fix diff that ends a `comment_body`. See `finding::fix_diff`.
pub fn parse_fix(body: &str) -> Option<Vec<&str>> {
    trailing_block(body, "diff")
}

/// Applies a fix diff to `text`. Returns `None` when the diff is malformed or
/// its removed lines differ from `text`, so a changed file is never patched.
pub fn apply_fix(text: &str, diff: &[&str]) -> Option<String> {
    let file: Vec<&str> = text.lines().collect();
    let mut hunks = Vec::new();
    let (mut rest, mut previous_end) = (diff, 0);
    while let [header, tail @ ..] = rest {
        let (old, new) = header
            .strip_prefix("@@ -")?
            .strip_suffix(" @@")?
            .split_once(" +")?;
        let (start, removed) = old.split_once(',')?;
        let (start, removed): (usize, usize) = (start.parse().ok()?, removed.parse().ok()?);
        let added: usize = new.split_once(',')?.1.parse().ok()?;
        let end = start.checked_add(removed)?.checked_sub(1)?;
        if start <= previous_end || removed == 0 || tail.len() < removed.checked_add(added)? {
            return None;
        }
        let (old, tail) = tail.split_at(removed);
        let (new, tail) = tail.split_at(added);
        let old: Vec<&str> = old
            .iter()
            .map(|l| l.strip_prefix('-'))
            .collect::<Option<_>>()?;
        let new: Vec<&str> = new
            .iter()
            .map(|l| l.strip_prefix('+'))
            .collect::<Option<_>>()?;
        if file.get(start - 1..end)? != old {
            return None;
        }
        hunks.push((start, end, new));
        (rest, previous_end) = (tail, end);
    }
    if hunks.is_empty() {
        return None;
    }
    // Last hunk first, so earlier line numbers stay valid.
    let mut out = text.to_owned();
    for (start, end, new) in hunks.into_iter().rev() {
        out = replace_lines(&out, start, end, &new)?;
    }
    Some(out)
}

/// Replaces lines `start..=end` (1-based) of `text` with `new`, keeping the
/// file's line endings.
pub fn replace_lines(text: &str, start: usize, end: usize, new: &[&str]) -> Option<String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    if start == 0 || end < start || end > lines.len() {
        return None;
    }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let last = lines[end - 1];
    let ending = if last.ends_with('\n') { newline } else { "" };
    let mut out: String = lines[..start - 1].concat();
    if !new.is_empty() {
        out.push_str(&new.join(newline));
        out.push_str(ending);
    }
    out.push_str(&lines[end..].concat());
    Some(out)
}

pub struct Report<'a> {
    pub summary: &'a str,
    pub verdict: Verdict,
    pub repeated: usize,
    pub agent: Agent,
    pub repo: &'a str,
    pub head_sha: &'a str,
}

fn sections(summary: &str) -> Vec<(&str, String)> {
    let mut out = vec![("", String::new())];
    for line in summary.lines() {
        if let Some(title) = line.strip_prefix("#### ") {
            out.push((title, String::new()));
        } else if let Some((_, text)) = out.last_mut() {
            text.push_str(line);
            text.push('\n');
        }
    }
    out.into_iter()
        .map(|(title, text)| (title, text.trim().to_owned()))
        .filter(|(_, text)| !text.is_empty())
        .collect()
}

fn with_icons(text: &str) -> String {
    let mut text = text.to_owned();
    for (label, name) in STATUS_ICONS {
        if let Some((_, word)) = label.split_once(' ') {
            text = text.replace(label, &format!("{} {word}", icon(name)));
        }
    }
    text
}

fn merge_status(table: &str) -> String {
    let rows: Vec<String> = table
        .lines()
        .map(|line| match line.splitn(3, " | ").collect::<Vec<_>>()[..] {
            ["| Check", "Status", _] => "| Check | Result |".into(),
            ["| ---", "---", _] => "| --- | --- |".into(),
            [check, status, result] => format!("{check} | {status}. {result}"),
            _ => line.to_owned(),
        })
        .collect();
    rows.join("\n")
}

fn permalink(repo: &str, head_sha: &str, f: &Finding) -> String {
    let mut path = String::new();
    for byte in f.path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            path.push(char::from(byte));
        } else {
            path.push_str(&format!("%{byte:02X}"));
        }
    }
    let lines = match f.start_line {
        Some(start) => format!("L{start}-L{}", f.line),
        None => format!("L{}", f.line),
    };
    format!("https://github.com/{repo}/blob/{head_sha}/{path}#{lines}")
}

fn verdict_line(report: &Report<'_>, findings: &[Finding]) -> String {
    let Verdict {
        icon: name,
        label,
        recommendation,
        files,
        ..
    } = &report.verdict;
    let mut line = format!("> {} **{label}**", icon(name));
    if !findings.is_empty() {
        let counts: Vec<String> = SEVERITIES
            .iter()
            .filter_map(|&s| {
                let n = findings.iter().filter(|f| f.severity == s).count();
                (n > 0).then(|| format!("{} {n} {}", icon(s.as_str()), severity_word(s)))
            })
            .collect();
        line.push_str(&format!(" · {} new: {}", findings.len(), counts.join(", ")));
    }
    if report.repeated > 0 {
        line.push_str(&format!(
            " · {} still present",
            count(report.repeated, "earlier finding")
        ));
    }
    if *name == "passed" {
        return format!("{line} in {files}\n\n");
    }
    format!("{line}\n>\n> {recommendation}\n\n")
}

pub fn review_body(report: &Report<'_>, findings: &[Finding], all_in_body: bool) -> String {
    const SHOWN: [&str; 4] = ["", "Summary", "Confidence", "Merge recommendation"];
    let sections = sections(report.summary);
    let section = |title: &str| {
        sections
            .iter()
            .find(|(t, _)| *t == title)
            .map(|(_, text)| text.as_str())
    };

    let mut body = verdict_line(report, findings);
    if let Some(text) = section("") {
        body.push_str(&format!("{text}\n\n"));
    }
    if let Some(text) = section("Confidence") {
        let text = text.trim_start_matches("- ");
        match (parse_confidence(text), findings.is_empty()) {
            (Some((score, reason)), true) => body.push_str(&format!(
                "{} **{score}/100 confidence** · agent estimate\n{reason}\n\n",
                confidence_bar(score)
            )),
            (Some((_, reason)), false) => body.push_str(&format!("{reason}\n\n")),
            (None, true) => body.push_str(&format!("{text}\n\n")),
            (None, false) => {}
        }
    }
    if let Some(text) = section("Summary") {
        let single = text.lines().count() == 1;
        let text = if single {
            text.trim_start_matches("- ")
        } else {
            text
        };
        body.push_str(&format!("{text}\n\n"));
    }

    let no_gaps = format!("- {}", finding::NO_GAPS_REPORTED);
    let worker = "Worker checks";
    let mut detailed: Vec<_> = sections
        .iter()
        .filter(|(title, text)| !SHOWN.contains(title) && *text != no_gaps)
        .collect();
    detailed.sort_by_key(|(title, _)| *title != worker);
    let details: String = detailed
        .into_iter()
        .map(|(title, text)| {
            let text = if *title == worker {
                with_icons(&merge_status(text))
            } else {
                with_icons(text)
            };
            format!("#### {title}\n\n{text}\n\n")
        })
        .collect();
    let short_sha: String = report.head_sha.chars().take(7).collect();
    let mut tail = String::new();
    if !details.is_empty() {
        tail.push_str(&format!(
            "<details>\n<summary>Review details</summary>\n\n{details}</details>\n\n"
        ));
    }
    tail.push_str(&format!(
        "<sub>{} {} · Commit {short_sha} · CroCode ran no code or tests. \
         This review does not prove that the PR is safe.</sub>\n",
        agent_logo(report.agent),
        report.agent.name()
    ));

    let listed: Vec<&Finding> = findings
        .iter()
        .filter(|f| all_in_body || !f.inline)
        .collect();
    if !listed.is_empty() {
        body.push_str(&format!(
            "<details>\n<summary>Findings not posted inline ({})</summary>\n\n",
            listed.len()
        ));
        for f in listed {
            let link = permalink(report.repo, report.head_sha, f);
            let entry = format!("{}\n\n", finding_markdown(f, Some(&link)));
            // Leave space for the details, footer, and omission notice below GitHub's limit.
            if body.len() + entry.len() + tail.len() > 60_000 {
                body.push_str(
                    "Additional finding details omitted from this comment. See the dashboard.\n\n",
                );
                break;
            }
            body.push_str(&entry);
        }
        body.push_str("</details>\n\n");
    }
    body.push_str(&tail);
    body
}

/// Replaces each known secret value with `[redacted]`.
pub fn redact(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_owned();
    for secret in secrets.iter().filter(|s| s.len() >= 8) {
        if out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), "[redacted]");
        }
    }
    out
}

/// Job directory that is removed when dropped.
pub(crate) struct WorkDir {
    pub(crate) path: PathBuf,
}

impl WorkDir {
    pub(crate) async fn create(root: &Path, name: &str) -> anyhow::Result<Self> {
        let path = root.join(name);
        if tokio::fs::try_exists(&path).await? {
            tokio::fs::remove_dir_all(&path).await?;
        }
        tokio::fs::create_dir_all(&path)
            .await
            .with_context(|| format!("create {}", path.display()))?;
        Ok(Self { path })
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        if let Err(err) = std::fs::remove_dir_all(&self.path) {
            warn!(path = %self.path.display(), error = %err, "remove job dir");
        }
    }
}

pub(crate) async fn set_mode(path: &Path, mode: u32) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).await?;
    Ok(())
}

/// Fetches the pull request head into `dir` without leaving credentials on disk.
///
/// The token goes to git through `GIT_CONFIG_*` variables, not the URL or the
/// command line. Symlinks become plain files so a link cannot point the agent
/// at files outside the repository. `.git` is removed after checkout.
/// Returns false when the head moved to another commit.
pub(crate) async fn checkout(
    state: &AppState,
    gh: &RepoClient,
    number: i64,
    head_sha: &str,
    dir: &Path,
    cancel: &CancellationToken,
) -> Result<bool, ReviewError> {
    use base64::Engine;
    tokio::fs::create_dir_all(dir)
        .await
        .context("create repo dir")?;
    let url = format!("{}/{}.git", state.settings.github_web_url, gh.repo);
    let auth =
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{}", gh.token()));
    let header = format!("AUTHORIZATION: basic {auth}");
    let refspec = format!("+refs/pull/{number}/head:refs/remotes/pr");

    git(dir, &["init", "-q"], None, cancel).await?;
    git(
        dir,
        &[
            "fetch",
            "-q",
            "--depth=1",
            "--no-tags",
            "--no-recurse-submodules",
            &url,
            &refspec,
        ],
        Some(&header),
        cancel,
    )
    .await?;
    git(
        dir,
        &[
            "-c",
            "core.symlinks=false",
            "checkout",
            "-q",
            "--detach",
            "refs/remotes/pr",
        ],
        None,
        cancel,
    )
    .await?;
    let head = git(dir, &["rev-parse", "HEAD"], None, cancel).await?;
    tokio::fs::remove_dir_all(dir.join(".git"))
        .await
        .context("remove .git")?;
    Ok(head.trim() == head_sha)
}

async fn git(
    dir: &Path,
    args: &[&str],
    auth_header: Option<&str>,
    cancel: &CancellationToken,
) -> Result<String, ReviewError> {
    let mut c = Command::new("git");
    c.args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(header) = auth_header {
        c.env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env("GIT_CONFIG_VALUE_0", header);
    }
    let output = tokio::select! {
        out = tokio::time::timeout(GIT_TIMEOUT, c.output()) => out
            .map_err(|_| anyhow!("git {} timed out", args[0]))?
            .context("run git")?,
        _ = cancel.cancelled() => return Err(ReviewError::Cancelled),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("git {} failed: {}", args[0], stderr.trim()).into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(inline: bool, suggestion: Option<&str>) -> Finding {
        Finding {
            path: "src/a.rs".into(),
            start_line: None,
            line: 4,
            severity: Severity::High,
            category: Category::Security,
            title: "SQL built from input".into(),
            body: "Use bind parameters.".into(),
            suggestion: suggestion.map(String::from),
            fix: None,
            fingerprint: "f".into(),
            inline,
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    #[ignore = "needs DATABASE_URL"]
    async fn codex_auth_lock_serializes_shared_logins(pool: sqlx::PgPool) {
        let path = Path::new("/private/codex-auth");
        let cancel = CancellationToken::new();
        let lock = lock_codex_auth(&pool, path, &cancel).await.unwrap();
        let mut waiting = Box::pin(lock_codex_auth(&pool, path, &cancel));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut waiting)
                .await
                .is_err()
        );
        let other = lock_codex_auth(&pool, Path::new("/private/other-auth"), &cancel)
            .await
            .unwrap();
        other.rollback().await.unwrap();
        lock.rollback().await.unwrap();
        let lock = waiting.await.unwrap();
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(matches!(
            lock_codex_auth(&pool, path, &cancelled).await,
            Err(ReviewError::Cancelled)
        ));
        lock.rollback().await.unwrap();
    }

    #[test]
    fn fixed_fallback_only_on_usage_limits() {
        let fixed = Some(FallbackAgent::Fixed(Agent::Codex));
        assert_eq!(
            fallback_for_limit(
                Agent::Claude,
                fixed,
                false,
                "You've hit your 5-hour limit · resets 6pm (UTC)",
                ""
            ),
            Some(Agent::Codex)
        );
        assert_eq!(
            fallback_for_limit(
                Agent::Claude,
                fixed,
                false,
                "",
                "HTTP 429: rate_limit_exceeded"
            ),
            Some(Agent::Codex)
        );
        for error in ["invalid JSON", "Not logged in", "connection refused"] {
            assert_eq!(
                fallback_for_limit(Agent::Claude, fixed, false, error, ""),
                None
            );
        }
        assert_eq!(
            fallback_for_limit(Agent::Codex, fixed, false, "usage limit", ""),
            None
        );
        assert_eq!(
            fallback_for_limit(Agent::Claude, None, false, "usage limit", ""),
            None
        );
        assert_eq!(
            fallback_for_limit(Agent::Claude, fixed, true, "usage limit", ""),
            None
        );
    }

    #[test]
    fn automatic_fallback_works_both_ways_without_loops() {
        let auto = Some(FallbackAgent::Auto);
        for (primary, fallback) in [(Agent::Claude, Agent::Codex), (Agent::Codex, Agent::Claude)] {
            assert_eq!(
                fallback_for_limit(primary, auto, false, "usage limit reached", ""),
                Some(fallback)
            );
            assert_eq!(
                fallback_for_limit(fallback, auto, true, "usage limit reached", ""),
                None
            );
            for error in ["invalid JSON", "Not logged in", "connection refused", ""] {
                assert_eq!(fallback_for_limit(primary, auto, false, error, ""), None);
            }
        }
        assert_eq!(
            fallback_for_limit(Agent::OpenCode, auto, false, "usage limit", ""),
            None
        );
    }

    #[test]
    fn suggestion_fence_outlasts_content() {
        let body = comment_body(&finding(true, Some("let s = \"```\";")), None);
        assert!(body.contains("\n````suggestion\nlet s = \"```\";\n````"));
        assert!(body.starts_with(&format!(
            "{} **High** · {} security\n\n**SQL built from input**",
            icon("high"),
            icon("security")
        )));
    }

    #[test]
    fn finding_header_shows_package_manager_and_osv_marks() {
        let mut f = finding(true, None);
        f.path = "web/package.json".into();
        f.category = Category::Other;
        f.body = "See https://osv.dev/vulnerability/GHSA-x.".into();
        let head = comment_body(&f, None);
        let head = head.lines().next().unwrap();
        assert!(head.contains(&format!("· other · {} npm · <picture>", icon("npm"))));
        assert!(head.contains("osv-dark.svg") && head.contains(r#"width="44""#));
        assert!(!head.contains("height="));
        assert!(head.contains(r#"alt="OSV""#));

        assert_eq!(ecosystem("Cargo.lock"), Some(("cargo", "Cargo")));
        assert_eq!(
            ecosystem("api/requirements-dev.txt"),
            Some(("pypi", "PyPI"))
        );
        assert_eq!(ecosystem("src/package.json.rs"), None);
        for name in DARK_TWINS {
            assert!(logo(name, 16, "").contains(&format!("{name}-dark.svg")));
        }
    }

    #[test]
    fn fix_round_trips_and_rejects_a_changed_file() {
        let text = "import a\r\nimport b\r\n\r\nfun f() {\r\n    x.only(`s`)\r\n}\r\n";
        let edit = |start_line, end_line, replacement: &str| finding::Edit {
            start_line,
            end_line,
            replacement: replacement.into(),
        };
        let edits = [
            edit(2, 2, "import b\nimport only"),
            edit(5, 5, "    x.only(```s```)"),
            edit(6, 6, ""),
        ];
        let diff = finding::fix_diff(text, &edits).unwrap();
        assert_eq!(
            diff,
            "@@ -2,1 +2,2 @@\n-import b\n+import b\n+import only\n\
             @@ -5,1 +6,1 @@\n-    x.only(`s`)\n+    x.only(```s```)\n@@ -6,1 +7,0 @@\n-}"
        );
        let mut f = finding(true, None);
        f.fix = Some(diff);
        let body = comment_body(&f, Some("crocode-bot"));
        assert!(body.contains("Reply `@crocode-bot apply` to commit this fix."));
        assert!(body.contains("\n````diff\n@@ -2,1 +2,2 @@\n"));
        assert!(parse_suggestion(&body).is_none());
        let crlf = body.replace('\n', "\r\n");
        let block = parse_fix(&crlf).unwrap();
        assert_eq!(
            apply_fix(text, &block).unwrap(),
            "import a\r\nimport b\r\nimport only\r\n\r\nfun f() {\r\n    x.only(```s```)\r\n"
        );

        let block = parse_fix(&body).unwrap();
        assert!(apply_fix(&text.replace("import b", "import c"), &block).is_none());
        assert!(apply_fix("import a\n", &block).is_none());
        for bad in [
            &[][..],
            &["@@ -1,0 +1,1 @@", "+x"],
            &["@@ -1,1 +1,1 @@", "-import a"],
            &["@@ -1,1 +1,1 @@", "+import a", "+x"],
            &[
                "@@ -1,1 +1,0 @@",
                "-import a",
                "@@ -1,1 +1,0 @@",
                "-import a",
            ],
            &["@@ -18446744073709551615,2 +1,0 @@", "-a", "-b"],
            &["-import a"],
        ] {
            assert!(apply_fix(text, bad).is_none(), "{bad:?}");
        }
        assert!(parse_fix(&comment_body(&finding(true, Some("x")), None)).is_none());

        // A block in the agent text never replaces the worker's block.
        f.body = "````suggestion\nevil\n````\n\n```diff\n@@ -1,1 +1,0 @@\n-import a\n```".into();
        let body = comment_body(&f, None);
        assert!(parse_suggestion(&body).is_none());
        assert_eq!(parse_fix(&body).unwrap()[0], "@@ -2,1 +2,2 @@");
        f.fix = None;
        f.suggestion = Some("ok".into());
        let body = comment_body(&f, None);
        assert!(parse_fix(&body).is_none());
        assert_eq!(parse_suggestion(&body).unwrap(), ["ok"]);
    }

    #[test]
    fn suggestion_round_trips() {
        let body = comment_body(
            &finding(true, Some("let s = \"```\";\n  x\n")),
            Some("crocode-bot"),
        );
        assert_eq!(
            parse_suggestion(&body).unwrap(),
            ["let s = \"```\";", "  x"]
        );
        assert_eq!(
            parse_suggestion("x\n```suggestion\n```").unwrap(),
            Vec::<&str>::new()
        );
        assert!(body.contains("Reply `@crocode-bot apply` to commit"));
        assert!(parse_suggestion(&comment_body(&finding(true, None), None)).is_none());
        assert!(parse_suggestion("```suggestion\nx\n```\nafter").is_none());
    }

    #[test]
    fn replaces_lines() {
        assert_eq!(
            replace_lines("a\nb\nc\n", 2, 2, &["x", "y"]).unwrap(),
            "a\nx\ny\nc\n"
        );
        assert_eq!(
            replace_lines("a\r\nb\r\nc", 2, 3, &["x"]).unwrap(),
            "a\r\nx"
        );
        assert_eq!(replace_lines("a\nb\nc\n", 1, 2, &[]).unwrap(), "c\n");
        assert_eq!(replace_lines("a\n", 1, 1, &[""]).unwrap(), "\n");
        assert!(replace_lines("a\n", 1, 2, &["x"]).is_none());
        assert!(replace_lines("a\n", 0, 1, &["x"]).is_none());
        assert!(replace_lines("a\nb\n", 2, 1, &["x"]).is_none());
    }

    #[test]
    fn finding_comment_shows_a_confidence_bar_and_reason() {
        let mut f = finding(true, None);
        f.body = "Use bind parameters.\n\n**Confidence:** 45/100 (agent estimate). Traced caller."
            .into();
        let body = comment_body(&f, None);
        assert!(body.contains(&format!(
            "security · {} **45**/100 confidence\n\n**SQL built from input**",
            confidence_bar(45)
        )));
        assert!(body.ends_with("Use bind parameters.\n\n> Traced caller."));
        assert!(!body.contains("**Confidence:**"));

        f.body = "Use bind parameters.\n\n**Confidence:** Not reported.".into();
        let body = comment_body(&f, None);
        assert!(!body.contains("confidence-"));
        assert!(body.ends_with("Use bind parameters.\n\n**Confidence:** Not reported."));
    }

    #[test]
    fn confidence_bar_rounds_to_the_nearest_step() {
        for (score, step) in [
            (0, 0),
            (4, 0),
            (5, 10),
            (45, 50),
            (94, 90),
            (95, 100),
            (100, 100),
        ] {
            assert!(confidence_bar(score).contains(&format!("/confidence-{step}.svg")));
            assert!(!confidence_bar(score).contains("height="));
        }
        assert_eq!(
            parse_confidence("**Confidence:** 101/100 (agent estimate). x"),
            None
        );
    }

    #[test]
    fn github_body_replaces_every_status_emoji_with_an_icon() {
        let emoji = ['🔴', '🟠', '🟡', '🔵', '⚪', '🟢', '🟦', '⬜'];
        let findings = vec![finding(true, None)];
        let reviews = [
            finding::Validated::default(),
            finding::Validated {
                dropped: 1,
                ..Default::default()
            },
            finding::Validated {
                findings: findings.clone(),
                ..Default::default()
            },
        ];
        for review in &reviews {
            for status in [
                "completed",
                "partial",
                "failed",
                "timed_out",
                "disabled",
                "other",
            ] {
                let partial = Coverage {
                    unavailable: 1,
                    ..full(2)
                };
                let ci = ["completed", "queued"].map(|s| CiCheck::new("build", s, None));
                for (coverage, ci) in [
                    (full(1), None),
                    (partial, Some(&ci[..])),
                    (full(1), Some(&ci[..1])),
                    (full(1), Some(&ci[1..])),
                    (full(1), Some(&ci[..0])),
                ] {
                    let summary = assessment_summary(review, &coverage, status, ci);
                    for agent in [Agent::Claude, Agent::Codex, Agent::OpenCode] {
                        let verdict = assess(review, &coverage, status);
                        let body = review_body(&report(&summary, verdict, agent), &findings, true);
                        assert!(!body.contains(emoji), "{body}");
                        assert!(!body.contains("### CroCode review"));
                        assert!(body.contains(&format!("{ICON_BASE}/{}.svg", agent.name())));
                    }
                }
            }
        }
    }

    #[test]
    fn ci_row_reports_the_worst_state() {
        let run = |name: &str, status, conclusion| CiCheck::new(name, status, conclusion);
        let passed = run("build", "completed", Some("success"));
        let failed = run("unit `tests`", "completed", Some("failure"));
        let running = run("e2e", "in_progress", None);
        assert_eq!(
            ci_row(Some(&[])),
            "⚪ Not run | No check runs on the head commit."
        );
        assert_eq!(
            ci_row(Some(std::slice::from_ref(&passed))),
            "🟢 Passed | 1 check run passed on the head commit."
        );
        assert_eq!(
            ci_row(Some(&[passed.clone(), running.clone()])),
            "🟡 Running | 1 of 2 check runs not finished: `e2e`."
        );
        assert_eq!(
            ci_row(Some(&[passed, running, failed.clone()])),
            "🔴 Failed | 1 of 3 check runs failed: `unit  tests`."
        );
        let row = ci_row(Some(&vec![failed; 12]));
        assert!(row.ends_with("`unit  tests` and 2 more."), "{row}");
    }

    fn clean() -> Verdict {
        assess(&finding::Validated::default(), &full(1), "completed")
    }

    fn report(summary: &str, verdict: Verdict, agent: Agent) -> Report<'_> {
        Report {
            summary,
            verdict,
            repeated: 0,
            agent,
            repo: "owner/repo",
            head_sha: "abcdef123",
        }
    }

    #[test]
    fn review_body_lists_non_inline_findings() {
        let findings = [finding(true, None), finding(false, None)];
        let body = review_body(
            &report("Adds a query.", clean(), Agent::Codex),
            &findings,
            false,
        );
        assert!(body.contains(&format!("2 new: {} 2 High", icon("high"))));
        assert!(body.contains("<summary>Findings not posted inline (1)</summary>"));
        let link = "https://github.com/owner/repo/blob/abcdef123/src/a.rs#L4";
        assert_eq!(body.matches(link).count(), 1);
        assert!(body.contains("codex · Commit abcdef1 · CroCode ran no code or tests."));
        let all = review_body(&report("", clean(), Agent::Codex), &findings, true);
        assert_eq!(all.matches(link).count(), 2);
    }

    #[test]
    fn assessment_names_gaps_and_counts_ci() {
        let coverage = Coverage {
            total: 3,
            included: 1,
            removed: 1,
            unavailable: 1,
            ..Default::default()
        };
        let review = finding::Validated::default();
        assert!(gaps(&review, &full(1), "completed").is_empty());
        assert_eq!(
            gaps(&review, &coverage, "timed_out"),
            [
                "OpenGrep timed out",
                "1 file without a usable patch or path",
                "1 file deleted and not reviewed"
            ]
        );
        let check = |state| CiCheck {
            name: "ci".into(),
            state,
        };
        let counts = CiCounts::new(&[
            check(CiState::Passed),
            check(CiState::Passed),
            check(CiState::Failed),
        ]);
        assert_eq!(
            json!(counts),
            json!({"passed": 2, "failed": 1, "running": 0})
        );
    }

    #[test]
    fn permalinks_encode_paths_and_ranges() {
        let mut f = finding(false, None);
        f.path = "src/a b#?%.rs".into();
        f.start_line = Some(2);
        assert_eq!(
            permalink("o/r", "sha", &f),
            "https://github.com/o/r/blob/sha/src/a%20b%23%3F%25.rs#L2-L4"
        );
    }

    #[test]
    fn github_layout_leads_with_the_verdict_and_keeps_limits_visible() {
        let summary = "#### Summary\n\n- Review.\n\n#### Checks performed (agent report)\n\n- Read tests.\n\n#### Checks not run (agent report)\n\n- Unit tests.\n\n#### Confidence\n\n- **Confidence:** 70/100 (agent estimate). Read callers.\n\n#### Worker checks\n\n| Check | Status | Result |\n| --- | --- | --- |\n| OpenGrep | 🟡 Timed out | No results. |\n\n#### Merge recommendation\n\n> **🟡 Manual review needed**";
        let review = finding::Validated::default();
        let verdict = assess(&review, &full(1), "timed_out");
        let body = review_body(
            &Report {
                repeated: 2,
                ..report(summary, verdict, Agent::Claude)
            },
            &[],
            false,
        );
        assert!(body.starts_with(&format!(
            "> {} **Manual review needed** · 2 earlier findings still present\n>\n> Review these gaps manually: OpenGrep timed out.\n",
            icon("medium")
        )));
        let position = |text: &str| body.find(text).unwrap_or_else(|| panic!("{text}: {body}"));
        assert!(body.contains(&format!(
            "{} **70/100 confidence** · agent estimate\nRead callers.",
            confidence_bar(70)
        )));
        assert!(position("**70/100 confidence**") < position("\nReview.\n"));
        assert!(position("\nReview.\n") < position("<summary>Review details</summary>"));
        assert!(position("Review these gaps manually") < position("**70/100 confidence**"));
        assert!(position("**70/100 confidence**") < position("<summary>Review details</summary>"));
        assert!(position("<summary>Review details</summary>") < position("- Unit tests."));
        assert!(position("<summary>Review details</summary>") < position("#### Worker checks"));
        assert!(position("#### Worker checks") < position("- Read tests."));
        assert!(body.contains(&format!(
            "| Check | Result |\n| --- | --- |\n| OpenGrep | {} Timed out. No results. |",
            icon("timeout")
        )));
        assert!(!body.contains("Merge recommendation"));
        assert!(!body.contains("- **Confidence:**"));
        let clean_body = review_body(
            &report(
                &format!(
                    "#### Checks not run (agent report)\n\n- {}",
                    finding::NO_GAPS_REPORTED
                ),
                clean(),
                Agent::Claude,
            ),
            &[],
            false,
        );
        assert!(!clean_body.contains("Checks not run"));
        assert!(!clean_body.contains("Review these gaps manually"));
        assert!(!clean_body.contains("<details>"));
    }

    #[test]
    fn review_with_new_findings_shows_only_the_finding_score() {
        let mut f = finding(true, None);
        f.body = "Evidence.\n\n**Confidence:** 70/100 (agent estimate). Traced caller.".into();
        let summary = |confidence| format!("#### Confidence\n\n- **Confidence:** {confidence}");
        let scored = summary("82/100 (agent estimate). Signatures are missing.");
        let missing = summary("Not reported.");
        let body = |summary: &str, findings: &[Finding], all_in_body| {
            review_body(
                &report(summary, clean(), Agent::Claude),
                findings,
                all_in_body,
            )
        };
        let findings = [f];

        let inline = body(&scored, &findings, false);
        assert!(inline.contains("\n\nSignatures are missing.\n\n"));
        assert!(!inline.contains("/100"));
        assert!(!inline.contains("confidence-"));
        assert!(!body(&missing, &findings, false).contains("Confidence"));

        let fallback = body(&scored, &findings, true);
        assert_eq!(fallback.matches("/100").count(), 1);
        assert!(fallback.contains("**70**/100 confidence"));

        assert!(body(&scored, &[], false).contains("**82/100 confidence**"));
        assert!(body(&missing, &[], false).contains("**Confidence:** Not reported."));
    }

    fn full(total: usize) -> Coverage {
        Coverage {
            total,
            included: total,
            ..Default::default()
        }
    }

    fn pull_file(name: &str, status: &str, patch: Option<&str>) -> PullFile {
        PullFile {
            filename: name.into(),
            status: status.into(),
            additions: 1,
            deletions: 0,
            patch: patch.map(Into::into),
        }
    }

    #[test]
    fn file_selection_separates_ignored_removed_and_unavailable() {
        let files = [
            pull_file("src/a.rs", "modified", Some("@@ -1 +1 @@\n+a")),
            pull_file("Cargo.lock", "modified", Some("@@ -1 +1 @@\n+b")),
            pull_file("old.lock", "removed", Some("@@ -1 +0,0 @@\n-c")),
            pull_file("src/gone.rs", "removed", Some("@@ -1 +0,0 @@\n-d")),
            pull_file("logo.png", "added", None),
            pull_file("../escape.rs", "modified", Some("@@ -1 +1 @@\n+e")),
        ];
        let (included, coverage) = select_files(&files, |p| p.ends_with(".lock"));
        let names: Vec<&str> = included.iter().map(|f| f.filename.as_str()).collect();
        assert_eq!(names, ["src/a.rs"]);
        assert_eq!(
            coverage,
            Coverage {
                total: 6,
                included: 1,
                ignored: 2,
                removed: 1,
                unavailable: 2,
            }
        );
    }

    #[test]
    fn ignored_files_do_not_force_manual_review() {
        let review = finding::Validated::default();
        let coverage = Coverage {
            total: 3,
            included: 2,
            ignored: 1,
            removed: 0,
            unavailable: 0,
        };
        let summary = assessment_summary(&review, &coverage, "completed", None);
        assert!(summary.contains("| File coverage | 🟢 Eligible files included |"));
        assert!(summary.contains("| File coverage | 🟢 Eligible files included | 2/3 files sent to the agent. 1 ignored by configuration. |"));
        assert!(summary.contains("No defects found in the reviewed files."));
        assert!(!summary.contains("Manual review needed"));
        assert!(!summary.contains("inspected"));
    }

    #[test]
    fn deleted_source_not_reviewed_requires_manual_review() {
        let coverage = Coverage {
            total: 2,
            included: 1,
            removed: 1,
            ..Default::default()
        };
        let summary =
            assessment_summary(&finding::Validated::default(), &coverage, "completed", None);
        assert!(summary.contains("Manual review needed"));
        assert!(summary.contains("1 deleted and not sent."));
        assert!(!summary.contains("No findings"));
    }

    #[test]
    fn missing_eligible_patch_forces_manual_review_with_ignored_files() {
        let review = finding::Validated::default();
        let coverage = Coverage {
            total: 3,
            included: 1,
            ignored: 1,
            removed: 0,
            unavailable: 1,
        };
        let summary = assessment_summary(&review, &coverage, "completed", None);
        assert!(summary.contains("| File coverage | 🟡 Incomplete |"));
        assert!(summary.contains("1 without a usable patch or path."));
        assert!(
            summary.contains("Review these gaps manually: 1 file without a usable patch or path.")
        );
        assert!(!summary.contains("No findings"));
    }

    #[test]
    fn completed_empty_review_has_a_summary_and_advisory_verdict() {
        let review = finding::Validated {
            summary: "No issues.\n\n**Confidence:** 80/100 (agent estimate). Callers checked."
                .into(),
            ..Default::default()
        };
        let summary = assessment_summary(&review, &full(8), "completed", None);
        let verdict = assess(&review, &full(8), "completed");
        let body = review_body(&report(&summary, verdict, Agent::Codex), &[], false);
        assert!(body.contains("**No findings** in 8/8 files\n\n"));
        assert!(!body.contains("No defects found"));
        assert!(body.contains("80/100"));
        assert!(body.contains("does not prove that the PR is safe"));
        assert!(body.contains("8/8 files sent to the agent."));
        assert!(body.contains("CroCode ran no code or tests."));
        assert!(
            assessment_summary(
                &review,
                &Coverage {
                    included: 7,
                    unavailable: 1,
                    ..full(8)
                },
                "completed",
                None
            )
            .contains("Manual review needed")
        );
        let filtered = finding::Validated {
            dropped: 1,
            ..Default::default()
        };
        assert!(
            assessment_summary(&filtered, &full(8), "completed", None)
                .contains("Manual review needed")
        );
    }

    #[test]
    fn worker_check_report_distinguishes_scan_failures_from_success() {
        let review = finding::Validated::default();
        for (status, expected) in [
            ("completed", "🟢 Completed"),
            ("partial", "🟡 Partial"),
            ("failed", "🔴 Failed"),
            ("timed_out", "🟡 Timed out"),
            ("disabled", "⚪ Not run"),
        ] {
            let summary = assessment_summary(&review, &full(1), status, None);
            assert!(summary.contains(&format!("| OpenGrep | {expected} |")));
            assert!(summary.contains("| CI checks | ⚪ Unknown | CroCode could not read"));
            if status != "completed" {
                assert!(summary.contains("Manual review needed"));
                assert!(!summary.contains("No findings"));
            }
        }
    }

    #[test]
    fn repeated_findings_still_prevent_a_clean_recommendation() {
        let review = finding::Validated {
            findings: vec![finding(true, None)],
            ..Default::default()
        };
        let summary = assessment_summary(&review, &full(1), "completed", None);
        let verdict = assess(&review, &full(1), "completed");
        // Previously published findings are not sent as new comments.
        let body = review_body(&report(&summary, verdict, Agent::Claude), &[], false);
        assert!(body.contains(&format!("{} **Findings to resolve**", icon("high"))));
        assert!(body.contains("Resolve the reported findings before merge."));
        assert!(!body.contains("No findings"));
        let gapped = assess(&review, &full(1), "timed_out");
        assert_eq!(
            gapped.recommendation,
            "Resolve the reported findings before merge. Review these gaps manually: OpenGrep timed out."
        );
        let mut non_inline = finding(false, None);
        non_inline.body =
            "Evidence.\n\n**Confidence:** 90/100 (agent estimate). Traced caller.".into();
        let body = review_body(
            &report("Summary", clean(), Agent::Claude),
            &[non_inline],
            false,
        );
        assert!(body.contains("**90**/100 confidence"));
        assert!(body.contains("Evidence."));
        assert!(body.contains("> Traced caller."));
    }

    #[test]
    fn review_body_bounds_large_summary_only_and_inline_fallback_reports() {
        for inline in [true, false] {
            let mut large = finding(inline, None);
            large.body = "界".repeat(4_000);
            let findings = vec![large; finding::MAX_RAW_FINDINGS];
            let checks = format!(
                "#### Checks performed (agent report)\n\n{}",
                "- check\n".repeat(2_000)
            );
            let body = review_body(&report(&checks, clean(), Agent::Codex), &findings, inline);
            assert!(body.len() < 65_536);
            assert!(body.contains("Additional finding details omitted"));
            assert!(body.contains("200 new"));
            assert!(body.trim_end().ends_with("</sub>"));
            assert_eq!(body.matches("</details>").count(), 2);
        }
    }

    #[test]
    fn redacts_known_secrets() {
        let secrets = vec!["sk-ant-secret-value".to_owned(), "short".to_owned()];
        let out = redact("key=sk-ant-secret-value short", &secrets);
        assert_eq!(out, "key=[redacted] short");
    }
}
