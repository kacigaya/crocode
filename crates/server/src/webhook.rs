//! GitHub webhook receiver.
//!
//! The handler checks the signature before it parses anything, records the
//! delivery ID to drop redeliveries, and only writes queue rows. Reviews run
//! in the worker.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use sha2::Sha256;
use tracing::{info, warn};

use crate::AppState;
use crate::db;
use crate::github::{RepoClient, status_code, valid_repo_name};
use crate::review::{apply_fix, parse_fix, parse_suggestion, replace_lines};

/// GitHub caps webhook payloads at 25 MB.
pub const MAX_BODY: usize = 25 * 1024 * 1024;

/// Checks `X-Hub-Signature-256` in constant time.
pub fn verify_signature(secret: &[u8], body: &[u8], header: Option<&str>) -> bool {
    let Some(sig) = header.and_then(|h| h.strip_prefix("sha256=")) else {
        return false;
    };
    let Ok(sig) = hex::decode(sig) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&sig).is_ok()
}

#[derive(Deserialize)]
struct Account {
    id: i64,
    login: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct InstallationRef {
    id: i64,
    account: Option<Account>,
    repository_selection: Option<String>,
}

#[derive(Deserialize)]
struct InstallationEvent {
    action: String,
    installation: InstallationRef,
}

#[derive(Deserialize)]
struct Repository {
    id: i64,
    full_name: String,
    owner: Account,
}

#[derive(Deserialize)]
struct PrRef {
    sha: String,
}

#[derive(Deserialize)]
struct PullRequest {
    number: i64,
    title: String,
    head: PrRef,
    base: PrRef,
}

#[derive(Deserialize)]
struct Login {
    login: String,
}

#[derive(Deserialize)]
struct PullRequestEvent {
    action: String,
    installation: Option<InstallationRef>,
    repository: Repository,
    pull_request: PullRequest,
    requested_reviewer: Option<Login>,
}

#[derive(Deserialize)]
struct Issue {
    number: i64,
    state: String,
    pull_request: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct CommentUser {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Comment {
    body: String,
    user: CommentUser,
    author_association: String,
}

#[derive(Deserialize)]
struct IssueCommentEvent {
    action: String,
    installation: Option<InstallationRef>,
    repository: Repository,
    issue: Issue,
    comment: Comment,
}

#[derive(Deserialize)]
struct Author {
    id: i64,
    login: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct ReviewComment {
    body: String,
    in_reply_to_id: Option<i64>,
    user: Author,
    author_association: String,
}

#[derive(Deserialize)]
struct PullNumber {
    number: i64,
}

#[derive(Deserialize)]
struct ReviewCommentEvent {
    action: String,
    installation: Option<InstallationRef>,
    repository: Repository,
    pull_request: PullNumber,
    comment: ReviewComment,
}

pub async fn handle(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, &'static str) {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if !verify_signature(
        &state.settings.github_webhook_secret,
        &body,
        header("x-hub-signature-256"),
    ) {
        warn!("webhook rejected: bad signature");
        return (StatusCode::UNAUTHORIZED, "bad signature");
    }
    let (Some(event), Some(delivery)) = (header("x-github-event"), header("x-github-delivery"))
    else {
        return (StatusCode::BAD_REQUEST, "missing event headers");
    };
    if delivery.len() > 100 {
        return (StatusCode::BAD_REQUEST, "bad delivery id");
    }
    match db::record_delivery(&state.db, delivery, event).await {
        Ok(true) => {}
        Ok(false) => return (StatusCode::OK, "duplicate delivery"),
        Err(err) => {
            warn!(error = %err, "record delivery");
            return (StatusCode::SERVICE_UNAVAILABLE, "database error");
        }
    }

    let result = match event {
        "ping" => Ok("pong"),
        "installation" => on_installation(&state, &body).await,
        "installation_repositories" => on_installation_repositories(&state, &body).await,
        "pull_request" => on_pull_request(&state, &body).await,
        "issue_comment" => on_issue_comment(&state, &body).await,
        "pull_request_review_comment" => on_review_comment(&state, &body).await,
        _ => Ok("ignored"),
    };
    match result {
        Ok(message) => {
            info!(event, delivery, message, "webhook handled");
            (StatusCode::ACCEPTED, message)
        }
        Err(err) => {
            warn!(event, delivery, error = %err, "webhook failed");
            // Let GitHub's manual redelivery work after a transient failure.
            let _ = sqlx::query("DELETE FROM webhook_deliveries WHERE id = $1")
                .bind(delivery)
                .execute(&state.db)
                .await;
            (StatusCode::UNPROCESSABLE_ENTITY, "could not process event")
        }
    }
}

async fn upsert(
    state: &AppState,
    i: &InstallationRef,
    fallback: Option<&Account>,
) -> anyhow::Result<()> {
    let Some(account) = i.account.as_ref().or(fallback) else {
        anyhow::bail!("installation has no account");
    };
    db::upsert_installation(
        &state.db,
        &db::InstallationUpsert {
            id: i.id,
            account_id: account.id,
            account_login: &account.login,
            account_type: &account.kind,
            repository_selection: i.repository_selection.as_deref(),
        },
    )
    .await?;
    Ok(())
}

async fn on_installation(state: &AppState, body: &[u8]) -> anyhow::Result<&'static str> {
    let e: InstallationEvent = serde_json::from_slice(body)?;
    match e.action.as_str() {
        "created" | "new_permissions_accepted" => {
            upsert(state, &e.installation, None).await?;
            db::set_installation_state(&state.db, e.installation.id, false, false).await?;
        }
        "unsuspend" => {
            db::set_installation_state(&state.db, e.installation.id, false, false).await?
        }
        "suspend" => db::set_installation_state(&state.db, e.installation.id, true, false).await?,
        "deleted" => db::set_installation_state(&state.db, e.installation.id, false, true).await?,
        _ => return Ok("ignored action"),
    }
    Ok("installation updated")
}

async fn on_installation_repositories(
    state: &AppState,
    body: &[u8],
) -> anyhow::Result<&'static str> {
    let e: InstallationEvent = serde_json::from_slice(body)?;
    upsert(state, &e.installation, None).await?;
    Ok("installation updated")
}

async fn on_pull_request(state: &AppState, body: &[u8]) -> anyhow::Result<&'static str> {
    let e: PullRequestEvent = serde_json::from_slice(body)?;
    let Some(installation) = &e.installation else {
        return Ok("no installation");
    };
    if !valid_repo_name(&e.repository.full_name) {
        anyhow::bail!("bad repository name");
    }
    let pr = &e.pull_request;
    let mut requested = false;
    match e.action.as_str() {
        "opened" | "reopened" | "synchronize" | "ready_for_review" => {}
        "review_requested" => {
            let Some(slug) = &state.settings.github_app_slug else {
                return Ok("ignored: no app slug");
            };
            let bot = format!("{slug}[bot]");
            if !e
                .requested_reviewer
                .as_ref()
                .is_some_and(|r| r.login.eq_ignore_ascii_case(&bot))
            {
                return Ok("ignored: other reviewer");
            }
            requested = true;
        }
        "closed" | "converted_to_draft" => {
            let reason = if e.action == "closed" {
                "pull request closed"
            } else {
                "pull request converted to draft"
            };
            db::cancel_pr_reviews(&state.db, e.repository.id, pr.number, None, reason).await?;
            return Ok("reviews cancelled");
        }
        _ => return Ok("ignored action"),
    }
    if !installation_enabled(state, installation, &e.repository).await? {
        return Ok("installation disabled");
    }
    let review = db::NewReview {
        installation_id: installation.id,
        repo_id: e.repository.id,
        repo_full_name: &e.repository.full_name,
        pr_number: pr.number,
        pr_title: &pr.title,
        head_sha: &pr.head.sha,
        base_sha: &pr.base.sha,
    };
    if requested {
        return request(state, &review).await;
    }
    // Drafts are queued too; the worker checks them against repository config.
    let id = db::enqueue_review(&state.db, &review).await?;
    Ok(if id.is_some() {
        "review queued"
    } else {
        "commit already reviewed"
    })
}

async fn on_issue_comment(state: &AppState, body: &[u8]) -> anyhow::Result<&'static str> {
    let e: IssueCommentEvent = serde_json::from_slice(body)?;
    if e.action != "created" {
        return Ok("ignored action");
    }
    let Some(slug) = &state.settings.github_app_slug else {
        return Ok("ignored: no app slug");
    };
    let Some(installation) = &e.installation else {
        return Ok("no installation");
    };
    if !valid_repo_name(&e.repository.full_name) {
        anyhow::bail!("bad repository name");
    }
    if e.issue.pull_request.is_none() {
        return Ok("ignored: not a pull request");
    }
    if e.issue.state != "open" {
        return Ok("ignored: pull request closed");
    }
    if e.comment.user.kind == "Bot" {
        return Ok("ignored: bot comment");
    }
    if !matches!(
        e.comment.author_association.as_str(),
        "OWNER" | "MEMBER" | "COLLABORATOR"
    ) {
        return Ok("ignored: not a collaborator");
    }
    if !mentions(&e.comment.body, slug) {
        return Ok("ignored: no mention");
    }
    if !installation_enabled(state, installation, &e.repository).await? {
        return Ok("installation disabled");
    }
    let pull = state
        .github
        .repo_client(installation.id, e.repository.id, &e.repository.full_name)
        .await?
        .pull(e.issue.number)
        .await?;
    if pull.state != "open" {
        return Ok("ignored: pull request closed");
    }
    request(
        state,
        &db::NewReview {
            installation_id: installation.id,
            repo_id: e.repository.id,
            repo_full_name: &e.repository.full_name,
            pr_number: e.issue.number,
            pr_title: &pull.title,
            head_sha: &pull.head.sha,
            base_sha: &pull.base.sha,
        },
    )
    .await
}

async fn on_review_comment(state: &AppState, body: &[u8]) -> anyhow::Result<&'static str> {
    let e: ReviewCommentEvent = serde_json::from_slice(body)?;
    if e.action != "created" {
        return Ok("ignored action");
    }
    let Some(slug) = &state.settings.github_app_slug else {
        return Ok("ignored: no app slug");
    };
    let Some(installation) = &e.installation else {
        return Ok("no installation");
    };
    if !valid_repo_name(&e.repository.full_name) {
        anyhow::bail!("bad repository name");
    }
    let Some(thread) = e.comment.in_reply_to_id else {
        return Ok("ignored: not a reply");
    };
    if e.comment.user.kind == "Bot" {
        return Ok("ignored: bot comment");
    }
    if !matches!(
        e.comment.author_association.as_str(),
        "OWNER" | "MEMBER" | "COLLABORATOR"
    ) {
        return Ok("ignored: not a collaborator");
    }
    if !apply_command(&e.comment.body, slug) {
        return Ok("ignored: no command");
    }
    if !installation_enabled(state, installation, &e.repository).await? {
        return Ok("installation disabled");
    }
    let number = e.pull_request.number;
    let (repo_id, repo) = (e.repository.id, e.repository.full_name.as_str());
    let gh = match state
        .github
        .write_client(installation.id, repo_id, repo)
        .await
    {
        Ok(gh) => gh,
        Err(err) => {
            warn!(error = %err, "create write token");
            let gh = state
                .github
                .repo_client(installation.id, repo_id, repo)
                .await?;
            let message = "CroCode cannot push to this repository. \
                Give the GitHub App **Contents: Read and write** access and approve it for this installation.";
            gh.reply(number, thread, message).await?;
            return Ok("apply: no contents write");
        }
    };
    let request = db::NewFixRequest {
        comment_id: thread,
        installation_id: installation.id,
        repo_id,
        repo_full_name: repo,
        pr_number: number,
    };
    let message = apply_suggestion(state, &gh, slug, &request, &e.comment.user).await?;
    gh.reply(number, thread, &message).await?;
    Ok("suggestion handled")
}

/// Commits the suggestion in a CroCode comment to the pull request branch, or
/// queues `request` when the comment has no code. Returns the reply for the
/// thread.
async fn apply_suggestion(
    state: &AppState,
    gh: &RepoClient,
    slug: &str,
    request: &db::NewFixRequest<'_>,
    user: &Author,
) -> anyhow::Result<String> {
    let (number, thread) = (request.pr_number, request.comment_id);
    if !gh.can_push(&user.login).await? {
        return Ok("Only users with write access can apply suggestions.".into());
    }
    let pull = gh.pull(number).await?;
    if pull.state != "open" {
        return Ok("The pull request is closed.".into());
    }
    let comment = gh.review_comment(thread).await?;
    let range = comment.range();
    let bot = format!("{slug}[bot]");
    if !comment
        .user
        .is_some_and(|u| u.login.eq_ignore_ascii_case(&bot))
    {
        return Ok(format!("Reply to a suggestion from @{bot} to apply it."));
    }
    let suggestion = parse_suggestion(&comment.body);
    let fix = parse_fix(&comment.body);
    // A fix names its own lines, so it does not need the comment position.
    if fix.is_none() && range.is_none() {
        return Ok("This comment is outdated. Request a new review.".into());
    }
    let same_repo = |r: &Option<crate::github::RepoId>| r.as_ref().map(|r| r.id);
    if same_repo(&pull.head.repo).is_none()
        || same_repo(&pull.head.repo) != same_repo(&pull.base.repo)
    {
        return Ok(fork_reply(suggestion.is_some()).into());
    }
    if suggestion.is_none() && fix.is_none() {
        return Ok(if db::request_fix(&state.db, request).await? {
            format!(
                "This comment has no code yet. CroCode is writing it. \
                 Check the code, then reply `@{slug} apply` again to commit it."
            )
        } else {
            "CroCode is already writing the code for this comment.".into()
        });
    }
    let Some((text, blob)) = gh.file(&comment.path, &pull.head.sha).await? else {
        return Ok("The file no longer exists.".into());
    };
    let updated = match (&suggestion, range) {
        (Some(new), Some((start, end))) => replace_lines(&text, start as usize, end as usize, new),
        _ => apply_fix(&text, fix.as_deref().unwrap_or_default()),
    };
    let Some(updated) = updated else {
        return Ok("The commented lines are no longer in the file.".into());
    };
    if updated == text {
        return Ok("The file already contains this change.".into());
    }
    let message = format!(
        "fix: apply suggestion from code review\n\nCo-authored-by: {login} <{id}+{login}@users.noreply.github.com>",
        login = user.login,
        id = user.id,
    );
    match gh
        .put_file(&comment.path, &pull.head.name, &blob, &updated, &message)
        .await
    {
        Ok(sha) => {
            // The commit is done, so a failure here only leaves the thread open.
            if let Err(err) = gh.resolve_thread(number, thread).await {
                warn!(error = %err, "resolve review thread");
            }
            Ok(format!("Applied in {sha}."))
        }
        Err(err) => match err.downcast_ref::<octocrab::Error>().and_then(status_code) {
            Some(409) => Ok("The file changed. Try again on the latest commit.".into()),
            Some(code) => {
                warn!(error = %err, "commit suggestion");
                Ok(format!(
                    "GitHub refused the commit (HTTP {code}). The branch may be protected."
                ))
            }
            None => Err(err),
        },
    }
}

fn fork_reply(has_suggestion: bool) -> &'static str {
    if has_suggestion {
        "CroCode cannot push to a fork. Apply the suggestion on GitHub instead."
    } else {
        "CroCode cannot push to a fork, and this comment has no suggestion to apply on GitHub. \
         Push the change to the fork branch yourself."
    }
}

async fn installation_enabled(
    state: &AppState,
    installation: &InstallationRef,
    repository: &Repository,
) -> anyhow::Result<bool> {
    // The repository owner is the installation account. This covers apps
    // installed before CroCode saw the installation event.
    let known = db::installation(&state.db, installation.id).await?;
    if known.is_none() {
        upsert(state, installation, Some(&repository.owner)).await?;
    }
    Ok(!known.is_some_and(|i| i.suspended || !i.enabled))
}

async fn request(state: &AppState, review: &db::NewReview<'_>) -> anyhow::Result<&'static str> {
    Ok(match db::request_review(&state.db, review).await? {
        db::ReviewRequest::Queued => "review queued",
        db::ReviewRequest::Active => "review already active",
        db::ReviewRequest::Busy => "review busy",
    })
}

fn mentions(body: &str, slug: &str) -> bool {
    if slug.is_empty() {
        return false;
    }
    let needle = format!("@{}", slug.to_ascii_lowercase());
    body.lines()
        .filter(|line| !line.trim_start().starts_with('>'))
        .any(|line| {
            let line = line.to_ascii_lowercase();
            line.match_indices(&needle).any(|(at, _)| {
                let rest = &line[at + needle.len()..];
                let rest = rest.strip_prefix("[bot]").unwrap_or(rest);
                line[..at]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric())
                    && rest
                        .chars()
                        .next()
                        .is_none_or(|c| !c.is_alphanumeric() && c != '-' && c != '_')
            })
        })
}

/// A line that is only `@slug apply`, outside code blocks.
fn apply_command(body: &str, slug: &str) -> bool {
    let slug = slug.to_ascii_lowercase();
    let commands = [format!("@{slug} apply"), format!("@{slug}[bot] apply")];
    let mut fenced = false;
    !slug.is_empty()
        && body.lines().any(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                fenced = !fenced;
                return false;
            }
            !fenced
                && !line.starts_with("    ")
                && !line.starts_with('\t')
                && commands.contains(&trimmed.to_ascii_lowercase())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sign(secret: &[u8], body: &[u8]) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret).unwrap();
        mac.update(body);
        format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
    }

    #[test]
    fn signature_checks() {
        let secret = b"0123456789abcdef";
        let body = br#"{"zen":"hi"}"#;
        let good = sign(secret, body);
        assert!(verify_signature(secret, body, Some(&good)));
        assert!(!verify_signature(secret, b"{}", Some(&good)));
        assert!(!verify_signature(b"other-secret-123", body, Some(&good)));
        assert!(!verify_signature(secret, body, None));
        assert!(!verify_signature(secret, body, Some("sha1=abc")));
        assert!(!verify_signature(secret, body, Some("sha256=zz")));
    }

    #[test]
    fn mention_matching() {
        let slug = "crocode-bot";
        for body in [
            "@crocode-bot",
            "please review @CroCode-Bot.",
            "@crocode-bot[bot] again",
            "(@crocode-bot)",
            "> quoted\n@crocode-bot",
        ] {
            assert!(mentions(body, slug), "{body}");
        }
        for body in [
            "",
            "crocode-bot",
            "mail@crocode-bot",
            "@crocode-bot2",
            "@crocode-bot-x",
            "@crocode-bot_x",
            "@crocode-bot[bot]x",
            "@crocode",
            "> @crocode-bot",
            "  >@crocode-bot",
        ] {
            assert!(!mentions(body, slug), "{body}");
        }
        assert!(!mentions("@ hello", ""));
    }

    #[test]
    fn fork_reply_names_the_github_button_only_for_suggestions() {
        assert!(fork_reply(true).contains("Apply the suggestion on GitHub"));
        assert!(!fork_reply(false).contains("Apply the suggestion"));
        assert!(fork_reply(false).contains("Push the change to the fork branch yourself."));
    }

    #[test]
    fn apply_command_matching() {
        let slug = "crocode-bot";
        for body in [
            "@crocode-bot apply",
            "thanks\n  @CroCode-Bot[bot] Apply  ",
            "```\nx\n```\n@crocode-bot apply",
        ] {
            assert!(apply_command(body, slug), "{body}");
        }
        for body in [
            "",
            "@crocode-bot",
            "@crocode-bot apply now",
            "please @crocode-bot apply",
            "> @crocode-bot apply",
            "@crocode-bot2 apply",
            "```\n@crocode-bot apply\n```",
            "~~~\n@crocode-bot apply",
            "    @crocode-bot apply",
            "\t@crocode-bot apply",
        ] {
            assert!(!apply_command(body, slug), "{body}");
        }
        assert!(!apply_command("@ apply", ""));
    }

    // Matches the documented example in GitHub's "Validating webhook deliveries".
    #[test]
    fn github_documented_vector() {
        let header = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
        assert!(verify_signature(
            b"It's a Secret to Everybody",
            b"Hello, World!",
            Some(header)
        ));
    }
}
