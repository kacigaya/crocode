//! One review: fetch, run the agent, validate, publish.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, anyhow};
use crocode_core::config::{CONFIG_PATH, RepoConfig};
use crocode_core::diff::FileDiff;
use crocode_core::finding::{self, Finding, Severity, ValidationOptions};
use crocode_core::prompt::{self, PromptFile};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::agents::{self, Agent, RESULT_FILE, valid_model};
use crate::github::{NewComment, NewReview, PullFile, RepoClient, status_code};
use crate::sandbox::RunError;
use crate::settings::FallbackAgent;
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
        &boundary,
    );
    let mut agent = agent;
    let mut model = model;
    let mut fallback_used = false;
    let mut agent_ms: i64 = 0;
    let mut usage = agents::Usage::default();
    let agent_review = loop {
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
        db::set_review_agent(&state.db, job.id, worker, agent.name(), model.as_deref()).await?;
        info!(review = %job.id, agent = agent.name(), "agent started");
        let attempt = crate::runner::run(
            settings,
            crate::runner::Request {
                agent,
                model: model.as_deref(),
                work_dir: &work.path,
                name: format!("crocode-{}", job.id.simple()),
                prompt: text.clone(),
                secrets: vec![gh.token().to_owned()],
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
        info!(review = %job.id, agent = agent.name(),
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
                    warn!(review = %job.id, agent = agent.name(), fallback = next.name(),
                        "agent usage limit reached; starting fallback");
                    agent = next;
                    model = None;
                    fallback_used = true;
                    // A partial result from the first agent must not be read by the fallback.
                    match tokio::fs::remove_file(output_dir.join(RESULT_FILE)).await {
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

    let validated = finding::validate(
        agent_review,
        &diffs,
        &ValidationOptions {
            min_severity: config.min_severity,
            max_inline: config.max_comments,
        },
    );
    let summary = assessment_summary(&validated, &coverage, sast_status);
    let seen = db::published_fingerprints(&state.db, job.repo_id, number, job.id).await?;
    // Findings that an earlier attempt of this review posted keep their rows.
    let own = db::review_published_fingerprints(&state.db, job.id).await?;
    let (new, repeated): (Vec<Finding>, Vec<Finding>) = validated
        .findings
        .into_iter()
        .filter(|f| !own.contains(&f.fingerprint))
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
    let rows: Vec<db::NewFinding<'_>> = new
        .iter()
        .chain(repeated.iter())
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
        let review_id = publish(&gh, number, &job.head_sha, agent, &summary, &new).await?;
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

fn assessment_summary(
    review: &finding::Validated,
    coverage: &Coverage,
    sast_status: &str,
) -> String {
    let gaps = review.dropped > 0
        || coverage.unavailable > 0
        || coverage.removed > 0
        || sast_status != "completed";
    let recommendation = if !review.findings.is_empty() {
        "Resolve the reported findings before merge."
    } else if gaps {
        "Manual review needed. Review coverage is incomplete."
    } else {
        "No blocking findings in the reviewed scope."
    };
    let (scan_status, scan_detail) = match sast_status {
        "completed" => (
            "🟢 Completed",
            "Results on added lines were provided to the agent as hints.",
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
    let verdict = if !review.findings.is_empty() {
        "🟠 Findings to resolve"
    } else if gaps {
        "🟡 Manual review needed"
    } else {
        "🟢 No blocking findings"
    };
    format!(
        "{}\n\n#### Worker checks\n\n\
         | Check | Status | Result |\n\
         | --- | --- | --- |\n\
         | OpenGrep | {scan_status} | {scan_detail} |\n\
         | File coverage | {coverage_status} | {included}/{total} changed file patches included in the agent prompt. \
         {ignored} ignored by configuration. {removed} deleted files not sent. \
         {unavailable} without a usable patch or path. |\n\
         | Finding validation | Completed | {} findings retained; {} filtered out. |\n\
         | Test execution | ⚪ Not run | Repository code and tests were not run. The review sandbox prohibits execution. |\n\n\
         #### Merge recommendation\n\n\
         > **{verdict}**\n\
         >\n\
         > {recommendation}\n\n\
         You decide whether to merge. This review does not prove the PR is safe.",
        review.summary,
        review.findings.len(),
        review.dropped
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
    head_sha: &str,
    agent: Agent,
    summary: &str,
    findings: &[Finding],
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
            body: comment_body(f),
        })
        .collect();
    let mut review = NewReview {
        commit_id: head_sha.to_owned(),
        body: review_body(summary, findings, agent, head_sha, false),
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
            review.body = review_body(summary, findings, agent, head_sha, true);
            Ok(gh.create_review(number, &review).await?)
        }
        Err(err) => Err(err.into()),
    }
}

fn severity_label(s: Severity) -> &'static str {
    match s {
        Severity::Critical => "🔴 Critical",
        Severity::High => "🟠 High",
        Severity::Medium => "🟡 Medium",
        Severity::Low => "🔵 Low",
        Severity::Info => "⚪ Info",
    }
}

/// Fence that is longer than any backtick run in `text`.
fn fence(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(longest.max(2) + 1)
}

pub fn comment_body(f: &Finding) -> String {
    let mut body = format!(
        "**{} · {}** — {}\n\n{}",
        severity_label(f.severity),
        f.category.as_str(),
        f.title,
        f.body
    );
    if let Some(suggestion) = &f.suggestion {
        let fence = fence(suggestion);
        body.push_str(&format!(
            "\n\n{fence}suggestion\n{}\n{fence}",
            suggestion.trim_end_matches('\n')
        ));
    }
    body
}

fn github_summary(summary: &str) -> String {
    let mut body = String::new();
    let mut details_open = false;
    for line in summary.lines() {
        if line.starts_with("#### ") && details_open {
            body.push_str("\n</details>\n\n");
            details_open = false;
        }
        if line == "#### Checks performed (agent report)" {
            body.push_str("<details>\n<summary>Checks performed (agent report)</summary>\n");
            details_open = true;
        } else {
            body.push_str(line);
        }
        body.push('\n');
    }
    if details_open {
        body.push_str("\n</details>\n");
    }
    body
}

pub fn review_body(
    summary: &str,
    findings: &[Finding],
    agent: Agent,
    head_sha: &str,
    all_in_body: bool,
) -> String {
    let mut body = String::from("### CroCode review\n\n");
    if !summary.trim().is_empty() {
        body.push_str(&github_summary(summary.trim()));
        body.push_str("\n\n");
    }
    let mut counts = [0usize; 5];
    for f in findings {
        let index = match f.severity {
            Severity::Critical => 0,
            Severity::High => 1,
            Severity::Medium => 2,
            Severity::Low => 3,
            Severity::Info => 4,
        };
        counts[index] += 1;
    }
    body.push_str(&format!(
        "#### New findings\n\n**New findings:** {}\n\n",
        findings.len()
    ));
    if findings.is_empty() {
        body.push_str("No new findings to post.\n");
    } else {
        body.push_str(&format!(
            "| 🔴 Critical | 🟠 High | 🟡 Medium | 🔵 Low | ⚪ Info |\n\
             | ---: | ---: | ---: | ---: | ---: |\n\
             | {} | {} | {} | {} | {} |\n",
            counts[0], counts[1], counts[2], counts[3], counts[4]
        ));
    }

    let listed: Vec<&Finding> = findings
        .iter()
        .filter(|f| all_in_body || !f.inline)
        .collect();
    if !listed.is_empty() {
        body.push_str("\nNot posted as inline comments:\n\n");
        for f in listed {
            let entry = format!(
                "- **{}** `{}:{}` {}\n\n{}\n\n",
                severity_label(f.severity),
                f.path.replace('`', "'"),
                f.line,
                f.title,
                f.body
            );
            // Leave space for the omission notice and footer below GitHub's limit.
            if body.len() + entry.len() > 60_000 {
                body.push_str(
                    "\nAdditional finding details omitted from this comment. See the dashboard.\n",
                );
                break;
            }
            body.push_str(&entry);
        }
    }
    let short_sha: String = head_sha.chars().take(7).collect();
    body.push_str(&format!(
        "\n<sub>Agent: {} · Commit {short_sha}</sub>\n",
        agent.name()
    ));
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

async fn set_mode(path: &Path, mode: u32) -> anyhow::Result<()> {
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
async fn checkout(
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
    use crocode_core::finding::Category;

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
        let body = comment_body(&finding(true, Some("let s = \"```\";")));
        assert!(body.contains("\n````suggestion\nlet s = \"```\";\n````"));
        assert!(body.starts_with("**🟠 High · security** — SQL built from input"));
    }

    #[test]
    fn review_body_lists_non_inline_findings() {
        let findings = [finding(true, None), finding(false, None)];
        let body = review_body("Adds a query.", &findings, Agent::Codex, "abcdef123", false);
        assert!(body.contains("**New findings:** 2"));
        assert!(body.contains("| 0 | 2 | 0 | 0 | 0 |"));
        assert_eq!(body.matches("`src/a.rs:4`").count(), 1);
        assert!(body.contains("Agent: codex · Commit abcdef1"));
        let all = review_body("", &findings, Agent::Codex, "abc", true);
        assert_eq!(all.matches("`src/a.rs:4`").count(), 2);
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
        let summary = assessment_summary(&review, &coverage, "completed");
        assert!(summary.contains("| File coverage | 🟢 Eligible files included |"));
        assert!(summary.contains("2/3 changed file patches included in the agent prompt."));
        assert!(summary.contains("1 ignored by configuration. 0 deleted files not sent."));
        assert!(summary.contains("No blocking findings in the reviewed scope."));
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
        let summary = assessment_summary(&finding::Validated::default(), &coverage, "completed");
        assert!(summary.contains("Manual review needed"));
        assert!(summary.contains("1 deleted files not sent"));
        assert!(!summary.contains("No blocking findings"));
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
        let summary = assessment_summary(&review, &coverage, "completed");
        assert!(summary.contains("| File coverage | 🟡 Incomplete |"));
        assert!(summary.contains("1 without a usable patch or path."));
        assert!(summary.contains("Manual review needed. Review coverage is incomplete."));
        assert!(!summary.contains("No blocking findings"));
    }

    #[test]
    fn completed_empty_review_has_a_summary_and_advisory_verdict() {
        let review = finding::Validated {
            summary: "No issues.\n\n**Confidence:** 80/100 (agent estimate). Callers checked."
                .into(),
            ..Default::default()
        };
        let summary = assessment_summary(&review, &full(8), "completed");
        let body = review_body(&summary, &[], Agent::Codex, "abcdef123", false);
        assert!(body.contains("**New findings:** 0"));
        assert!(body.contains("80/100"));
        assert!(body.contains("No blocking findings in the reviewed scope."));
        assert!(body.contains("You decide whether to merge."));
        assert!(body.contains("8/8 changed file patches included in the agent prompt"));
        assert!(body.contains("tests were not run"));
        assert!(
            assessment_summary(
                &review,
                &Coverage {
                    included: 7,
                    unavailable: 1,
                    ..full(8)
                },
                "completed"
            )
            .contains("Manual review needed")
        );
        let filtered = finding::Validated {
            dropped: 1,
            ..Default::default()
        };
        assert!(
            assessment_summary(&filtered, &full(8), "completed").contains("Manual review needed")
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
            let summary = assessment_summary(&review, &full(1), status);
            assert!(summary.contains(&format!("| OpenGrep | {expected} |")));
            assert!(summary.contains("| Test execution | ⚪ Not run |"));
            if status != "completed" {
                assert!(summary.contains("Manual review needed"));
                assert!(!summary.contains("No blocking findings"));
            }
        }
    }

    #[test]
    fn repeated_findings_still_prevent_a_clean_recommendation() {
        let review = finding::Validated {
            findings: vec![finding(true, None)],
            ..Default::default()
        };
        let summary = assessment_summary(&review, &full(1), "completed");
        // Previously published findings are not sent as new comments.
        let body = review_body(&summary, &[], Agent::Claude, "abc", false);
        assert!(body.contains("Resolve the reported findings before merge."));
        assert!(!body.contains("No blocking findings"));
        let mut non_inline = finding(false, None);
        non_inline.body =
            "Evidence.\n\n**Confidence:** 90/100 (agent estimate). Traced caller.".into();
        let body = review_body("Summary", &[non_inline], Agent::Claude, "abc", false);
        assert!(body.contains("90/100"));
        assert!(body.contains("Evidence."));
    }

    #[test]
    fn review_body_bounds_large_summary_only_and_inline_fallback_reports() {
        for inline in [true, false] {
            let mut large = finding(inline, None);
            large.body = "界".repeat(4_000);
            let findings = vec![large; finding::MAX_RAW_FINDINGS];
            let body = review_body("Summary", &findings, Agent::Codex, "abc", inline);
            assert!(body.len() < 65_536);
            assert!(body.contains("Additional finding details omitted"));
            assert!(body.contains("| 0 | 200 | 0 | 0 | 0 |"));
            assert!(body.contains("Agent: codex"));
        }
    }

    #[test]
    fn github_check_details_close_before_visible_limits_and_verdict() {
        let summary = "#### Summary\n\n- Review.\n\n#### Checks performed (agent report)\n\n- Read tests.\n\n#### Checks not run (agent report)\n\n- Unit tests.";
        let body = github_summary(summary);
        assert_eq!(body.matches("<details>").count(), 1);
        assert_eq!(body.matches("</details>").count(), 1);
        assert!(body.find("</details>").unwrap() < body.find("#### Checks not run").unwrap());
        let final_section = github_summary("#### Checks performed (agent report)\n\n- Read tests.");
        assert!(final_section.ends_with("</details>\n"));
    }

    #[test]
    fn redacts_known_secrets() {
        let secrets = vec!["sk-ant-secret-value".to_owned(), "short".to_owned()];
        let out = redact("key=sk-ant-secret-value short", &secrets);
        assert_eq!(out, "key=[redacted] short");
    }
}
