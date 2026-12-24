# Pull request page plan

The dashboard gets one page for each pull request at
`/pulls/{installation}/{owner}/{repo}/{number}`. It has three tabs, built one at a time.
Tabs appear when the second one exists.

| Step | View | State |
| --- | --- | --- |
| 1 | Findings | Built |
| 2 | Content: description, files, commits | Planned |
| 3 | History: findings against reviews | Planned |
| 4 | Pull request list of an installation | Planned |

## Step 1: Findings

- `GET /api/v1/installations/{id}/pulls/{owner}/{repo}/{number}` returns live pull request details.
  It works without a review. `head_sha` shows if the branch has newer commits than the review.
- `GET /api/v1/reviews/{id}` adds `assessment`: gaps, file coverage, CI counts, and confidence.
  Migration `0008_review_assessment.sql` adds the column. It is `null` for older reviews,
  because their facts exist only as prose in `summary`.
- Each finding adds `review_count` and `posted`. Both cover the whole pull request and match
  findings by fingerprint.
- `reported` is `false` for a posted finding that a new run of the same commit did not repeat.
  The page hides it. Migration `0009_reported_findings.sql` adds the column.

## Step 2: Content

- The pull request endpoint adds `body`. The page renders it as escaped text, like review summaries.
  Limit it to 8,000 characters, the limit the agent prompt uses.
- `GET .../pulls/{owner}/{repo}/{number}/files?page=1` returns path, previous path, status, additions,
  deletions, and patch, 100 files for each page. GitHub sends no patch for binary and very large files.
- `GET .../pulls/{owner}/{repo}/{number}/commits` returns SHA, first message line, and time, with the
  review of each commit or `null`. CroCode reviews head commits only.
- All calls use the user token and a cache of 60 seconds. Nothing is stored.

## Step 3: History

- `GET .../pulls/{owner}/{repo}/{number}/findings` returns one entry for each fingerprint: title, path, line,
  severity, and the IDs of the succeeded reviews that reported it.
- A changed title or changed code gives a finding a new fingerprint. The page must say "not reported",
  not "fixed".
- Reviews older than 30 days are deleted, so history starts there.

## Step 4: List

- `GET /api/v1/installations/{id}/pulls` adds severity counts and the number of gaps to `review`.
- GitHub search does not return head commits, so the list does not show newer commits.
