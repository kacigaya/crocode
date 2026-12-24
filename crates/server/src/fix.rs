//! Writes the missing code of a finding comment after an apply command.
//!
//! The worker only edits the comment. The user checks the code and sends the
//! command again to commit it, so unread agent code never reaches the branch.

use anyhow::{Context, anyhow};
use crocode_core::config::{CONFIG_PATH, RepoConfig, truncate_chars};
use crocode_core::finding::{self, AgentReview, GeneratedCode};
use crocode_core::prompt::{self, FixRequest};
use tokio_util::sync::CancellationToken;

use crate::review::{self, AgentRequest, ReviewError, WorkDir};
use crate::{AppState, db};

const MOVED: &str =
    "The pull request changed while CroCode wrote the code. Send the command again.";

/// Returns the reply for the thread, or `None` when reviews are disabled.
pub async fn execute(
    state: &AppState,
    job: &db::FixJob,
    cancel: &CancellationToken,
) -> Result<Option<String>, ReviewError> {
    let settings = &state.settings;
    let Some(installation) = db::installation(&state.db, job.installation_id).await? else {
        return Ok(None);
    };
    if installation.suspended || !installation.enabled {
        return Ok(None);
    }
    let reply = |text: &str| Ok(Some(text.to_owned()));

    let gh = state
        .github
        .repo_client(job.installation_id, job.repo_id, &job.repo_full_name)
        .await?;
    let number = i64::from(job.pr_number);
    let pull = gh.pull(number).await?;
    if pull.state != "open" {
        return reply("The pull request is closed.");
    }
    let config = match gh.file_text(CONFIG_PATH, &pull.base.sha).await? {
        Some(text) => {
            RepoConfig::parse(&text).map_err(|e| ReviewError::Permanent(e.to_string()))?
        }
        None => RepoConfig::default(),
    };
    if !config.enabled {
        return reply("CroCode is disabled in `.crocode.yml`.");
    }
    let (agent, model) = review::select_agent(settings, &config, &installation)?;
    let comment = gh.review_comment(job.comment_id).await?;
    if has_code(&comment.body) {
        return reply(READY);
    }
    let Some((start, end)) = comment.range() else {
        return reply("This comment is outdated. Request a new review.");
    };
    if gh.size_kb().await? > settings.max_repo_size_mb * 1024 {
        return reply("The repository is larger than the configured limit.");
    }

    let name = format!("crocode-fix-{}", job.comment_id);
    let work = WorkDir::create(&settings.work_dir, &name).await?;
    let repo_dir = work.path.join("repo");
    let output_dir = work.path.join("output");
    for dir in [&work.path.join("input"), &output_dir] {
        tokio::fs::create_dir_all(dir)
            .await
            .context("create job dir")?;
    }
    if !review::checkout(state, &gh, number, &pull.head.sha, &repo_dir, cancel).await? {
        return reply(MOVED);
    }
    review::set_mode(&output_dir, 0o777).await?;
    let path = finding::normalize_path(&comment.path)
        .ok_or_else(|| ReviewError::Permanent("invalid comment path".into()))?;
    let source = tokio::fs::read_to_string(repo_dir.join(&path))
        .await
        .map_err(|err| ReviewError::Permanent(format!("read commented file: {err}")))?;

    let prompt = prompt::build_fix(
        &FixRequest {
            path: &path,
            start_line: start,
            line: end,
            comment: &comment.body,
            diff_hunk: &comment.diff_hunk,
        },
        config.instructions.as_deref(),
        &uuid::Uuid::new_v4().simple().to_string(),
    );
    let run = review::run_agent(
        state,
        AgentRequest {
            review: None,
            agent,
            model,
            work_dir: &work.path,
            name,
            prompt,
            token: gh.token(),
        },
        cancel,
    )
    .await?;
    let Some(code) = code(&run.review, &path, &source, start, end) else {
        return Ok(Some(no_code(&run.review)));
    };
    let (suggestion, fix) = match &code {
        GeneratedCode::Suggestion(code) => (Some(code.as_str()), None),
        GeneratedCode::Fix(diff) => (None, Some(diff.as_str())),
    };

    if gh.pull(number).await?.head.sha != pull.head.sha {
        return reply(MOVED);
    }
    if cancel.is_cancelled() {
        return Err(ReviewError::Cancelled);
    }
    let latest = gh.review_comment(job.comment_id).await?;
    if has_code(&latest.body) {
        return reply(READY);
    }
    let block = review::code_block(suggestion, fix, settings.github_app_slug.as_deref());
    gh.edit_review_comment(job.comment_id, &(latest.body + &block))
        .await
        .map_err(|err| ReviewError::Retry(anyhow!(err).context("edit comment")))?;
    reply(READY)
}

const READY: &str = "CroCode added the code to its comment above. Check it, then send the command again to commit it.";

fn has_code(body: &str) -> bool {
    review::parse_suggestion(body).is_some() || review::parse_fix(body).is_some()
}

fn code(
    review: &AgentReview,
    path: &str,
    source: &str,
    start: u32,
    end: u32,
) -> Option<GeneratedCode> {
    let finding = review
        .findings
        .iter()
        .find(|f| finding::normalize_path(&f.path).as_deref() == Some(path))?;
    finding::generated_code(source, finding.fix.as_deref()?, start, end)
}

fn no_code(review: &AgentReview) -> String {
    let mut reason = finding::sanitize_text(review.summary.trim());
    truncate_chars(&mut reason, 500);
    let quoted: String = reason.lines().map(|line| format!("\n> {line}")).collect();
    format!("CroCode could not write a complete change to this file.\n{quoted}")
        .trim_end()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent_review(value: serde_json::Value) -> AgentReview {
        serde_json::from_value(value).unwrap()
    }

    fn answer(path: &str, fix: serde_json::Value) -> AgentReview {
        agent_review(serde_json::json!({
            "summary": "Adds the check.",
            "findings": [{
                "path": path, "start_line": 2, "line": 3, "severity": "info",
                "category": "other", "title": "", "body": "", "suggestion": null,
                "fix": fix, "confidence": null
            }]
        }))
    }

    #[test]
    fn generated_code_ends_the_comment_so_apply_reads_it() {
        let source = "a\nb\nc\n";
        let body = "**Title**\n\nText.\n\n> reason";
        assert!(!has_code(body));

        let edit = serde_json::json!([{"start_line": 2, "end_line": 3, "replacement": "x\n```"}]);
        let Some(GeneratedCode::Suggestion(new)) =
            code(&answer("src/a.rs", edit.clone()), "src/a.rs", source, 2, 3)
        else {
            panic!("no suggestion");
        };
        let body = body.to_owned() + &review::code_block(Some(&new), None, Some("crocode-bot"));
        assert_eq!(review::parse_suggestion(&body).unwrap(), ["x", "```"]);
        assert!(has_code(&body));

        let outside = serde_json::json!([{"start_line": 1, "end_line": 1, "replacement": "x"}]);
        let Some(GeneratedCode::Fix(diff)) =
            code(&answer("src/a.rs", outside), "src/a.rs", source, 2, 3)
        else {
            panic!("no fix");
        };
        let body = "Text.".to_owned() + &review::code_block(None, Some(&diff), None);
        let lines = review::parse_fix(&body).unwrap();
        assert_eq!(review::apply_fix(source, &lines).unwrap(), "x\nb\nc\n");

        assert!(code(&answer("src/b.rs", edit), "src/a.rs", source, 2, 3).is_none());
        let null = serde_json::Value::Null;
        assert!(code(&answer("src/a.rs", null), "src/a.rs", source, 2, 3).is_none());
    }

    #[test]
    fn missing_code_reply_quotes_the_sanitized_reason() {
        let review = agent_review(serde_json::json!({
            "summary": "Ask @admin.\n![x](https://evil.test)", "findings": []
        }));
        assert_eq!(
            no_code(&review),
            "CroCode could not write a complete change to this file.\n\n\
             > Ask @\u{200B}admin.\n> !\\[x](https://evil.test)"
        );
        assert_eq!(
            no_code(&AgentReview::default()),
            "CroCode could not write a complete change to this file."
        );
    }
}
