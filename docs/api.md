# REST API

The Rust API listens on port 8080. The dashboard calls it from the server side only.

## Authentication

Send the GitHub user access token of the signed-in user:

```
Authorization: Bearer <github user access token>
```

The API calls `GET /user/installations` on GitHub to find the installations the user can access. It caches the result for 60 seconds. The API never stores user tokens.

Errors use this shape:

```json
{ "error": "message" }
```

Status codes: `401` for a missing or bad token, `403` for no access, `404` for unknown IDs, `409` for a review in the wrong state, `422` for bad input.

## Endpoints

### `GET /healthz`

No auth. Returns `ok`.

### `GET /api/v1/me`

```json
{ "id": 1, "login": "octocat" }
```

### `GET /api/v1/agents`

Agents that this server can run, and the models that each agent CLI reports.

```json
{
  "agents": ["claude", "codex"],
  "default": "claude",
  "models": {
    "claude": [{ "id": "opus", "name": "Latest: Claude Opus 5.5" }],
    "codex": [{ "id": "gpt-6", "name": "GPT-6" }]
  },
  "health": {
    "claude": { "available": true, "checked_at": "2026-11-02T10:00:00Z" },
    "codex": null
  }
}
```

`health` shows the result of the latest model list run for each agent.
`available` is false when the run failed or listed no models.
A failed run keeps the models of the last success.
`health` is `null` until the first run. The check shows that the CLI starts in
the sandbox. It does not prove that review credentials work.

The worker detects models at start and every 6 hours. It runs each list
command in the sandbox:

- Claude Code: the aliases named in `claude --help`, then the active models from the
  [Models API](https://docs.claude.com/en/api/models-list) with their versions and names.
  Claude Code has no list command. An alias is named after the newest model of its line.
  The Models API call uses `ANTHROPIC_API_KEY` or `CLAUDE_CODE_OAUTH_TOKEN` and respects `ANTHROPIC_BASE_URL`.
  Without credentials, or with Bedrock or Vertex, the list holds the aliases only.
- Codex: `codex debug models`, listed models only. Codex gets no credentials for this command.
- OpenCode: `opencode models`. OpenCode gets the provider keys, so the list shows configured providers.

An agent maps to `[]` until its first detection. The list is a suggestion.
Settings accept any valid model name.

### `GET /api/v1/installations`

Installations that the user can access and that exist in the database.

```json
[
  {
    "id": 123,
    "account_id": 456,
    "account_login": "acme",
    "account_type": "Organization",
    "repository_selection": "selected",
    "suspended": false,
    "created_at": "2026-11-01T10:00:00Z",
    "settings": { "enabled": true, "agent": "claude", "model": null },
    "digest": {
      "enabled": true,
      "webhook_host": "hooks.slack.com",
      "sent_at": "2026-11-01T10:00:00Z",
      "attempted_at": "2026-11-01T10:00:00Z",
      "error": null
    },
    "can_admin": true
  }
]
```

`account_id` is the GitHub user or organization ID.
`can_admin` is true when the user owns the account or is an organization admin.
`settings.agent` and `settings.model` are `null` when the installation uses the server default.
`digest` describes the weekly security digest. The API never returns the webhook URL. It returns the host only.
`digest.error` holds the reason for the last failed send. It is `null` after a successful send.

### `GET /api/v1/installations/{id}`

One installation, same shape as above.

### `PATCH /api/v1/installations/{id}/settings`

Needs `can_admin`. All fields are optional. Set `model` to `null` to use the agent default.

```json
{
  "enabled": true,
  "agent": "codex",
  "model": "gpt-5.1-codex",
  "digest_webhook_url": "https://hooks.slack.com/services/T000/B000/XXXX"
}
```

Set `digest_webhook_url` to turn on the weekly security digest. Set it to `null` to turn it off.
Leave it out to keep the current value. The URL must use `https`, port 443, and a public host name.
The API rejects IP addresses, credentials in the URL, and local names with `422`.
A new URL clears the last result. The first digest to it goes out within about 10 minutes.
See [Weekly security digest](configuration.md#weekly-security-digest).

Returns the updated installation.

### `GET /api/v1/installations/{id}/reviews?limit=50&before=<RFC 3339 time>`

Newest first. `limit` is 1 to 100, default 50.
Add `repo=<owner/name>&pr=<number>` to list the reviews of one pull request.
Set both or neither. Otherwise the API returns `422`. The name match ignores case.
Add `repo_id=<GitHub repository ID>` to match by ID instead, so a renamed repository keeps its reviews.

```json
[
  {
    "id": "6f1c0b9e-1a2b-4c3d-8e9f-0a1b2c3d4e5f",
    "installation_id": 123,
    "repo_full_name": "acme/api",
    "pr_number": 42,
    "pr_title": "Add login",
    "head_sha": "abc123...",
    "status": "succeeded",
    "agent": "claude",
    "model": null,
    "attempts": 1,
    "finding_count": 3,
    "error": null,
    "created_at": "2026-11-01T10:00:00Z",
    "finished_at": "2026-11-01T10:03:00Z",
    "agent_duration_ms": 95000,
    "input_tokens": 24388,
    "cached_input_tokens": 12288,
    "output_tokens": 512
  }
]
```

`status` is one of `queued`, `running`, `succeeded`, `failed`, `cancelled`, `skipped`.
`agent` is `null` until a worker starts an agent for the review. The worker records the agent before the run.
`model` is the model that the agent reported, or the requested model. `null` means the agent default.

`agent_duration_ms` is the time in agent processes, including a fallback run. It is set for succeeded reviews.
The token fields are the counts that the agent CLI reported, summed over fallback runs.
Input counts include cached input. Each field is `null` when the CLI reported no value.

| Agent | Source |
| --- | --- |
| Claude Code | `modelUsage` in the JSON result. Input is input plus cache reads plus cache writes. |
| Codex | `usage` of each `turn.completed` JSONL event. The worker runs `codex exec --json`. |
| OpenCode | `part.tokens` of each `step_finish` event. Output includes reasoning tokens. |

`error` holds the failure reason of a failed review. For a cancelled review it holds one of
`superseded`, `pull request closed`, `pull request converted to draft`, `installation removed`,
or `cancelled from the dashboard`.

### `GET /api/v1/installations/{id}/stats`

Totals for the last 30 days, the review retention period.

```json
{
  "days": 30,
  "reviews": 8,
  "succeeded": 7,
  "failed": 1,
  "in_progress": 0,
  "pull_requests": 6,
  "repositories": 2,
  "median_duration_secs": 412.5,
  "findings": 7,
  "published": 7,
  "severity": [{ "name": "high", "count": 4 }],
  "categories": [{ "name": "bug", "count": 5 }],
  "daily": [{ "date": "2026-10-04", "reviews": 0, "failed": 0 }],
  "agents": [{
    "name": "claude",
    "reviews": 8,
    "succeeded": 7,
    "failed": 1,
    "median_agent_secs": 95.0,
    "usage_reviews": 7,
    "input_tokens": 170716,
    "cached_input_tokens": 86016,
    "output_tokens": 3584,
    "models": ["claude-opus-5-5"]
  }]
}
```

`median_duration_secs` is the time from queue to result for succeeded reviews.
It is `null` when no review succeeded. `categories` holds the five most common.
`daily` has one entry for each UTC day, oldest first.
`agents` has one entry for each agent that started a review, most used first.
`usage_reviews` counts the reviews that reported tokens. The token sums cover only those reviews.

### `GET /api/v1/installations/{id}/pulls`

Open pull requests in installation repositories that the user can access.
The API calls GitHub with the user token and caches the result for 60 seconds.

```json
{
  "truncated": false,
  "pulls": [
    {
      "repo_full_name": "acme/api",
      "number": 42,
      "title": "Add login",
      "draft": false,
      "author": "octocat",
      "author_id": 1,
      "comments": 2,
      "created_at": "2026-11-01T09:00:00Z",
      "updated_at": "2026-11-01T10:00:00Z",
      "review": {
        "id": "6f1c0b9e-1a2b-4c3d-8e9f-0a1b2c3d4e5f",
        "status": "succeeded",
        "head_sha": "abc123...",
        "finding_count": 3,
        "created_at": "2026-11-01T10:00:00Z"
      }
    }
  ]
}
```

The API uses GitHub search, last updated first, with at most 100 results.
`truncated` is true when GitHub has more. `review` is the newest CroCode review
of the pull request, or `null`. A GitHub failure returns `502`.

### `GET /api/v1/installations/{id}/pulls/{owner}/{repo}/{number}`

Live details of one pull request, read with the user token. It works without a review.
The response is the same as for `GET /api/v1/reviews/{id}/pull`.
`repo_full_name` is the current name, which differs from the path after a repository rename.

The API returns `404` when the repository does not belong to the installation account, which it
checks by account ID, or GitHub does not show the pull request to the user, and `502` for other GitHub failures.

### `POST /api/v1/installations/{id}/review-requests`

Requests a review of the current head commit of an open pull request.
Requires `can_admin`. This works like a bot mention: it runs on drafts, and a
commit with a finished review is reviewed again.

```json
{ "repo": "acme/api", "number": 42 }
```

The API checks with the user token that the repository belongs to the
installation, then reads the pull request from GitHub.

```json
{ "status": "queued" }
```

`status` is `queued`, or `active` when a review of the head commit is already
queued or running. The API returns `403` without admin access, `404` for a
repository outside the installation, `409` when reviews are off, the pull
request is not open, or a cancelled run is still stopping, `422` for invalid
input, and `502` when GitHub fails.

### `GET /api/v1/installations/{id}/app-access`

Compares GitHub App access with what CroCode needs.
The API calls GitHub with the App JWT and caches the result for 60 seconds.

```json
{
  "app_missing": ["issues: read", "issue_comment events"],
  "installation_missing": ["issues: read", "issue_comment events"],
  "app_settings_url": "https://github.com/settings/apps/crocode-bot"
}
```

`app_missing` lists what the App settings lack. `installation_missing` lists
what this installation has not approved. Both are empty when access is
complete. The dashboard shows a notice when `installation_missing` is not
empty. A GitHub failure returns `502`.

### `GET /api/v1/reviews/{id}`

One review with its findings.

For completed reviews, `summary` includes confidence, an advisory merge recommendation,
and review coverage. It uses Markdown tables, a confidence meter, sections, and bullet points for checks performed,
checks not run, worker check results, and review advice. Agent-reported checks are labeled.
Test-code inspection does not mean that tests were executed.
The worker check results include a **CI checks** row with the state of the head commit's GitHub check runs.
Each finding's `body` includes its confidence and reason.
Scores range from 0 to 100. They are agent estimates, not measured probabilities.
Missing or invalid scores show as “Not reported.” Older reviews keep their original text.
The confidence of a finding is only in its `body`.

```json
{
  "review": { "...": "same shape as a list item" },
  "summary": "Text of the review summary or skip reason",
  "findings": [
    {
      "id": "…",
      "path": "src/auth.rs",
      "start_line": null,
      "line": 120,
      "severity": "high",
      "category": "security",
      "title": "Token compared with ==",
      "body": "Explanation",
      "suggestion": "replacement code or null",
      "published": true,
      "reported": true,
      "review_count": 2,
      "posted": true
    }
  ],
  "files": [
    { "path": "src/auth.rs", "patch": "@@ -118,3 +118,4 @@ ..." }
  ],
  "sast": { "status": "completed", "results": [] },
  "assessment": {
    "gaps": ["OpenGrep timed out"],
    "files_included": 11,
    "files_total": 12,
    "ci": { "passed": 9, "failed": 0, "running": 0 },
    "confidence": 82
  }
}
```

`reported` is `false` when a new run of the same commit did not report a finding that an
earlier run posted. `published` tells if this review posted the finding. `posted` tells if any review of the
pull request posted it, because a repeated finding is posted one time only.
`review_count` is the number of succeeded reviews of the pull request, up to this one,
that reported the finding. A changed title or changed code starts a new count.

`assessment` holds facts that the worker recorded when the review succeeded.
It is `null` for other states and for reviews from before migration `0008_review_assessment.sql`.
`gaps` lists what the review did not check. `ci` counts the check runs at review time, and is
`null` when CroCode could not read them. `confidence` is the agent estimate from 0 to 100, or `null`.

`sast` holds the static analysis results that the agent received as hints:

```json
{
  "status": "completed",
  "results": [{
    "rule_id": "python.lang.security.audit.subprocess-shell-true",
    "path": "app.py",
    "line": 3,
    "end_line": 3,
    "severity": "error",
    "message": "Found 'subprocess' function with 'shell=True'."
  }]
}
```

`status` is `completed`, `partial`, `failed`, `timed_out`, or `null` when the scan did not run.
`partial` means OpenGrep finished with errors, so some results can be missing.
Results cover added lines only, most severe first, at most 50. They can be false positives.

`files` holds the GitHub PR patch of each file with findings, as reviewed.
Patches over 256 KiB are left out. Reviews from before this field have none.

`severity` is one of `critical`, `high`, `medium`, `low`, `info`.

### `GET /api/v1/reviews/{id}/pull`

Live pull request details from GitHub, read with the user token.

```json
{
  "repo_id": 987,
  "repo_full_name": "acme/api",
  "title": "Add login",
  "head_sha": "abc123...",
  "state": "open",
  "draft": false,
  "author": "octocat",
  "author_id": 1,
  "base_ref": "main",
  "head_ref": "feat/login",
  "additions": 78,
  "deletions": 45,
  "changed_files": 3,
  "commits": 2,
  "created_at": "2026-11-01T09:00:00Z"
}
```

`state` is `open`, `closed`, or `merged`. The API returns `404` when GitHub does
not show the pull request to the user, and `502` for other GitHub failures.

### `POST /api/v1/reviews/{id}/retry`

Needs `can_admin`. Queues a failed or cancelled review again with fresh attempts. No body.
Returns the review with status `queued`.

The review must be the newest review of its pull request, and no other review of it may be queued or running.
Otherwise the API returns `409`. This rule stops an old commit from replacing a newer one.
A cancelled running review also returns `409` until its worker stops the agent, within about 20 seconds.
This keeps two runs of one review apart.
A retry clears the error, agent, model, timing, and token fields. It keeps the GitHub review ID,
so a review that was already posted is not posted twice. The queue time restarts.

### `POST /api/v1/reviews/{id}/cancel`

Needs `can_admin`. Cancels a queued or running review. No body.
Returns the review with status `cancelled` and error `cancelled from the dashboard`.
Other states return `409`. A running agent stops at the next worker heartbeat, within about 20 seconds.

Both endpoints return `404` for a review that the user cannot see and `403` for a user without `can_admin`.

### `GET /api/v1/installations/{id}/vulnerabilities`

Live open Dependabot alerts for repositories in this installation that the signed-in user can access.
Requires the GitHub App's read-only **Dependabot alerts** repository permission (`vulnerability_alerts`).
The user must also have access to the repository's security alerts.

`page` defaults to `1`. Each page reads five repositories. Follow `next_page` until it is null.
Each repository includes all its open alerts, including advisories without a CVE ID.
Alert requests run concurrently with a 12-second timeout per repository.
A failed or timed-out repository has `alerts: null`. This does not mean it has no vulnerabilities.
A failed repository-list request returns `502`. No alert data or user token is stored.

```json
{
  "total_repositories": 1,
  "next_page": null,
  "repositories": [{
    "repo_full_name": "acme/api",
    "coverage": "readable",
    "checked_at": "2026-11-02T10:00:00Z",
    "last_success_at": "2026-11-02T10:00:00Z",
    "alerts": [{
      "number": 1,
      "dependency": {
        "package": { "ecosystem": "npm", "name": "example" },
        "manifest_path": "package-lock.json",
        "scope": "runtime"
      },
      "security_advisory": {
        "ghsa_id": "GHSA-example",
        "cve_id": null,
        "summary": "Advisory summary",
        "epss": { "percentage": 0.00045 }
      },
      "security_vulnerability": {
        "severity": "high",
        "vulnerable_version_range": "< 2.0.0",
        "first_patched_version": { "identifier": "2.0.0" }
      }
    }]
  }]
}
```

This is GitHub's alert inventory for the default branch, not a full code or dependency scan.
Fixed and dismissed alerts are excluded. An empty response does not prove that a repository is safe.

#### Coverage fields

Each repository has a `coverage` value:

| Value | Meaning |
| --- | --- |
| `readable` | All open alert pages were read. `alerts` is an array. |
| `access_denied` | GitHub returned 401 or 403 without rate-limit headers. Check App permissions and the user's security access. |
| `unavailable` | GitHub returned 404. Access, disabled alerts, or a removed repository can cause this. |
| `rate_limited` | GitHub returned 429, or 403 with rate-limit headers. |
| `timed_out` | The repository alert read exceeded 12 seconds. |
| `failed` | A network, server, or response error prevented the read. |

All failure states have `alerts: null`. A failed read never returns a partial alert list.
`checked_at` is the completion time of the latest attempt.
`last_success_at` is the latest successful read recorded for this token hash, installation, and repository.
The API keeps at most 10,000 success timestamps in memory. It removes the oldest when full.
History resets on API restart. It is not shared across tokens or API processes. Tokens are not stored in history.
Use persistent shared storage if history must survive restarts or span API replicas.

Coverage measures alert access. It does not confirm that dependency scanning is enabled.
GitHub's separate settings endpoint requires read-only Administration access. CroCode does not request that permission.

The dashboard filters advisory text, repository, package, severity, dependency scope, and patch availability on the current repository page.
Filters run in the browser and do not change this API response. Coverage stays unfiltered. The dashboard URL and page links keep the filters.

#### Fix first order

`security_advisory.epss` contains GitHub's EPSS data when available. It can be null or absent.
Its `percentage` field is a probability from 0 to 1, not a value from 0 to 100. The field can also be null.
The dashboard displays a percentage and treats missing, non-finite, or out-of-range values as unknown.
EPSS estimates whether a published CVE will be exploited in the next 30 days. It is not evidence of active exploitation.
See [FIRST's EPSS documentation](https://www.first.org/epss/).

By default, the dashboard ranks matching open alerts from readable repositories on the current page:

1. Higher severity comes first. Unknown severity follows the known severities.
2. Within a severity, higher known EPSS probability comes first. Unknown EPSS follows known values, including zero. Unknown does not mean low risk.
3. If those fields are equal, alerts with a listed patch come first.
4. Repository name and alert number break ties.

The order restarts on each repository page. No combined risk score is calculated.
`view=repositories` groups the alerts by repository. Changing filters and moving between pages keep the selected view.
Alerts from unreadable repositories are not listed. The page shows how many repositories could not be checked.
