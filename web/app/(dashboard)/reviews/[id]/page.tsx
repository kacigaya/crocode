import { AlertTriangle, ExternalLink, Info } from "lucide-react";
import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import { FileJump } from "@/components/file-jump";
import { PageHeader } from "@/components/page-header";
import { ReviewControls } from "@/components/review-controls";
import { ReviewReport } from "@/components/review-report";
import { ReviewFindings } from "@/components/review-findings";
import { severityColor, StatusBadge } from "@/components/status-badge";
import { TimeAgo } from "@/components/time-ago";
import {
  Alert,
  AlertAction,
  AlertDescription,
  AlertTitle,
} from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Tabs, TabsList, TabsPanel, TabsTab } from "@/components/ui/tabs";
import { api, optionalApi } from "@/lib/api";
import { canCancel, canRetry, explainReview } from "@/lib/failure";
import {
  formatCount,
  formatDuration,
  formatSeconds,
  formatTime,
  validReviewId,
} from "@/lib/format";
import {
  type Installation,
  type PullDetail,
  type Review,
  type ReviewDetail,
} from "@/lib/types";
import { fileAnchor, findingsHeadline, groupFindings } from "@/lib/findings";
import { cn } from "@/lib/utils";

export const metadata: Metadata = { title: "Review" };

const pullState: Record<PullDetail["state"] | "draft", string> = {
  open: "Open",
  draft: "Draft",
  merged: "Merged",
  closed: "Closed",
};
/** States without findings to show and without a failure reason. */
const waiting: Partial<Record<Review["status"], [string, string]>> = {
  queued: [
    "The review is queued",
    "It waits for a worker. Reload the page to follow it.",
  ],
  running: [
    "The review is running",
    "Reload the page to see new findings.",
  ],
  skipped: [
    "The review was skipped",
    "Review policy skipped this pull request.",
  ],
};

const notices: Record<string, string> = {
  retry: "The review is queued again. Reload the page to follow it.",
  cancel:
    "The review is cancelled. A running agent stops within about 20 seconds.",
};
const errors: Record<string, string> = {
  forbidden: "Only an account owner or organization admin can control reviews.",
  conflict:
    "The review changed state, or a newer review of this pull request exists. Reload the page.",
  api: "Cannot reach the CroCode API. Try again.",
};

export default async function ReviewPage({
  params,
  searchParams,
}: {
  params: Promise<{ id: string }>;
  searchParams: Promise<{ done?: string; error?: string }>;
}) {
  const { id } = await params;
  const { done, error } = await searchParams;
  if (!validReviewId(id)) notFound();
  const {
    review,
    summary,
    findings,
    files = [],
    sast = { status: null, results: [] },
  } = await api<ReviewDetail>(`/api/v1/reviews/${id}`);
  const timelineQuery = new URLSearchParams({
    repo: review.repo_full_name,
    pr: String(review.pr_number),
    limit: "50",
  });
  const [installation, pull, timeline] = await Promise.all([
    api<Installation>(`/api/v1/installations/${review.installation_id}`),
    optionalApi<PullDetail>(`/api/v1/reviews/${id}/pull`),
    api<Review[]>(
      `/api/v1/installations/${review.installation_id}/reviews?${timelineQuery}`,
    ),
  ]);
  const webUrl = (
    process.env.GITHUB_WEB_URL?.trim() || "https://github.com"
  ).replace(/\/$/, "");
  const pullUrl = `${webUrl}/${review.repo_full_name}/pull/${review.pr_number}`;
  const state = pull
    ? pullState[pull.state === "open" && pull.draft ? "draft" : pull.state]
    : null;
  const failure = explainReview(review);
  // Only the newest review of a pull request can run again.
  const newest = timeline[0]?.id === review.id;
  const showControls =
    installation.can_admin &&
    (canCancel(review.status) || (canRetry(review.status) && newest));
  const controls = showControls && (
    <AlertAction>
      <ReviewControls
        id={review.id}
        retry={canRetry(review.status) && newest}
        cancel={canCancel(review.status)}
      />
    </AlertAction>
  );
  const pending = waiting[review.status];
  const groups = groupFindings(findings);
  const posted = findings.filter((f) => f.published).length;
  const duration = formatDuration(review.created_at, review.finished_at);
  const details = [
    ["Agent", review.agent ?? "Not picked yet"],
    ["Model", review.model ?? "Agent default"],
    ["Duration", duration ?? "–"],
    [
      "Agent time",
      formatSeconds(
        review.agent_duration_ms === null
          ? null
          : review.agent_duration_ms / 1000,
      ) ?? "–",
    ],
    ["Input tokens", formatCount(review.input_tokens) ?? "Not reported"],
    ["Output tokens", formatCount(review.output_tokens) ?? "Not reported"],
    [
      "Cached input",
      formatCount(review.cached_input_tokens) ?? "Not reported",
    ],
    ["Attempts", String(review.attempts)],
    ["Queued", formatTime(review.created_at)],
    [
      "Finished",
      review.finished_at ? formatTime(review.finished_at) : "Not finished",
    ],
    ["Commit", review.head_sha.slice(0, 12)],
  ];

  return (
    <>
      <PageHeader
        crumbs={[
          {
            label: installation.account_login,
            href: `/installations/${installation.id}`,
          },
          { label: `${review.repo_full_name}#${review.pr_number}` },
        ]}
        title={review.pr_title}
        description={
          pull && (
            <>
              {state}
              {pull.author && `, by ${pull.author}`}.{" "}
              {pull.changed_files.toLocaleString("en")}{" "}
              {pull.changed_files === 1 ? "file" : "files"} in {pull.commits}{" "}
              {pull.commits === 1 ? "commit" : "commits"},{" "}
              <span className="font-mono text-xs tabular-nums">
                <span className="text-success-foreground">
                  +{pull.additions.toLocaleString("en")}
                </span>{" "}
                <span className="text-destructive-foreground">
                  −{pull.deletions.toLocaleString("en")}
                </span>
              </span>
              , from{" "}
              <span className="break-all font-mono text-xs">{pull.head_ref}</span>{" "}
              into{" "}
              <span className="break-all font-mono text-xs">{pull.base_ref}</span>
            </>
          )
        }
        actions={
          <Button variant="outline" render={<a href={pullUrl} />}>
            View on GitHub
            <ExternalLink aria-hidden="true" />
          </Button>
        }
      />

      {error && errors[error] && (
        <Alert variant="error" role="alert">
          <AlertDescription>{errors[error]}</AlertDescription>
        </Alert>
      )}
      {!error && done && notices[done] && (
        <Alert variant="success" role="status">
          <AlertDescription>{notices[done]}</AlertDescription>
        </Alert>
      )}

      {review.status === "succeeded" && (
        <section aria-labelledby="result-title">
          <h2 id="result-title" className="text-xl font-semibold tabular-nums">
            {findingsHeadline(findings)}
          </h2>
          <p className="mt-1 text-pretty text-sm tabular-nums text-muted-foreground">
            The review succeeded
            {duration && ` in ${duration}`}.
            {findings.length > 0 &&
              ` ${posted} of ${findings.length} ${findings.length === 1 ? "finding is" : "findings are"} posted on GitHub.`}
          </p>
        </section>
      )}
      {pending && (
        <Alert
          variant={review.status === "running" ? "info" : "default"}
          role="status"
        >
          <Info aria-hidden="true" />
          <AlertTitle>{pending[0]}</AlertTitle>
          <AlertDescription>
            {review.status === "skipped" && summary
              ? `Reason: ${summary}.`
              : pending[1]}
          </AlertDescription>
          {controls}
        </Alert>
      )}

      {failure && (
        <Alert variant={review.status === "failed" ? "error" : "info"}>
          <AlertTriangle />
          <AlertTitle>{failure.title}</AlertTitle>
          <AlertDescription>
            <p>
              {failure.detail}
              {failure.action && ` ${failure.action}`}
            </p>
            {review.error && (
              <details className="mt-1 w-full">
                <summary className="w-fit cursor-pointer rounded-sm text-xs">
                  Error details
                </summary>
                {/* Agent output is untrusted: render it as plain text, never as HTML. */}
                <p className="mt-1 whitespace-pre-wrap break-words font-mono text-xs">
                  {review.error}
                </p>
              </details>
            )}
          </AlertDescription>
          {controls}
        </Alert>
      )}

      <Tabs
        defaultValue={
          findings.length > 0
            ? "findings"
            : review.status === "succeeded"
              ? "summary"
              : "run"
        }
        className="gap-0"
      >
        <TabsList variant="underline" className="w-full max-w-full justify-start overflow-x-auto border-b">
          <TabsTab value="findings" className="grow-0">
            Findings
            <span className="tabular-nums text-muted-foreground">
              {findings.length}
            </span>
          </TabsTab>
          <TabsTab value="summary" className="grow-0">
            Summary
          </TabsTab>
          <TabsTab value="sast" className="grow-0">
            Static analysis
            <span className="tabular-nums text-muted-foreground">
              {sast.results.length}
            </span>
          </TabsTab>
          <TabsTab value="run" className="grow-0">
            Run
          </TabsTab>
        </TabsList>

        <TabsPanel value="findings" keepMounted className="pt-6">
          {findings.length === 0 ? (
            <p className="text-sm text-muted-foreground">
              {review.status === "succeeded"
                ? "The agent found no problems in this pull request."
                : review.status === "queued" || review.status === "running"
                  ? "This review is not finished. Reload the page to see new findings."
                  : "This review has no findings. The reason is above."}
            </p>
          ) : (
            <div
              className={cn(
                "grid items-start gap-x-10 gap-y-5",
                groups.length > 1 && "lg:grid-cols-[minmax(0,1fr)_14rem]",
              )}
            >
              {groups.length > 1 && (
                <FileJump
                  files={groups.map((group) => ({
                    path: group.path,
                    count: group.findings.length,
                  }))}
                />
              )}
              <div className="min-w-0">
                <ReviewFindings findings={findings} files={files} />
              </div>
              {groups.length > 1 && (
                <nav
                  aria-labelledby="files-title"
                  className="hidden lg:sticky lg:top-6 lg:block lg:max-h-[calc(100dvh-3rem)] lg:overflow-y-auto"
                >
                  <h2 id="files-title" className="px-2 pb-2 text-sm font-medium">
                    Files with findings
                  </h2>
                  <ol className="text-sm">
                    {groups.map(({ path, findings: list, worst }, index) => (
                      <li key={path}>
                        <a
                          href={`#${fileAnchor(index)}`}
                          title={path}
                          className="flex items-center gap-2 rounded-md px-2 py-1.5 hover:bg-accent"
                        >
                          <span
                            aria-hidden="true"
                            className={cn("size-2 shrink-0 rounded-full", severityColor[worst])}
                          />
                          <span dir="rtl" className="min-w-0 flex-1 truncate text-left font-mono text-xs">
                            <bdi>{path}</bdi>
                          </span>
                          <span className="text-xs tabular-nums text-muted-foreground">
                            {list.length}
                            <span className="sr-only">
                              {list.length === 1 ? " finding" : " findings"}, worst is {worst}
                            </span>
                          </span>
                        </a>
                      </li>
                    ))}
                  </ol>
                </nav>
              )}

            </div>
          )}
        </TabsPanel>

        <TabsPanel value="summary" keepMounted className="pt-6">
          <ReviewReport
            text={summary || "No summary is available for this review."}
            className="max-w-4xl"
          />
        </TabsPanel>

        <TabsPanel value="sast" keepMounted className="space-y-4 pt-6">
          <p className="max-w-3xl text-sm text-muted-foreground">
            {sast.status === null
              ? "Static analysis did not run for this review."
              : sast.status === "completed"
                ? "OpenGrep results on added lines. The agent received them as hints and reported only the ones it confirmed. Results can be false positives."
                : sast.status === "partial"
                  ? "OpenGrep finished with errors, so some results can be missing. The agent received the results below as hints. Results can be false positives."
                  : sast.status === "timed_out"
                  ? "Static analysis timed out. The agent reviewed without it."
                  : "Static analysis failed. The agent reviewed without it."}
          </p>
          {(sast.status === "completed" || sast.status === "partial") &&
            sast.results.length === 0 && (
            <p className="text-sm text-muted-foreground">
              OpenGrep found nothing on the added lines.
            </p>
          )}
          {sast.results.length > 0 && (
            <ul aria-label="Static analysis results" className="max-w-3xl divide-y">
              {sast.results.map((r) => (
                <li key={`${r.rule_id}:${r.path}:${r.line}`} className="space-y-1 py-4">
                  <div className="flex flex-wrap items-center gap-2">
                    <Badge
                      variant={
                        r.severity === "error"
                          ? "error"
                          : r.severity === "warning"
                            ? "warning"
                            : "secondary"
                      }
                      className="capitalize"
                    >
                      {r.severity}
                    </Badge>
                    <span className="break-all font-mono text-xs">
                      {r.path}:{r.line}
                      {r.end_line > r.line && `-${r.end_line}`}
                    </span>
                  </div>
                  {/* Rule text and paths are rendered as plain text. */}
                  <p className="text-sm break-words">{r.message}</p>
                  <p className="break-all font-mono text-xs text-muted-foreground">
                    {r.rule_id}
                  </p>
                </li>
              ))}
            </ul>
          )}
        </TabsPanel>

        <TabsPanel value="run" keepMounted className="grid gap-x-16 gap-y-10 pt-6 lg:grid-cols-2">
          <section aria-labelledby="run-title">
            <h2 id="run-title" className="font-semibold">
              This run
            </h2>
            <dl className="mt-3 grid grid-cols-[auto_minmax(0,1fr)] gap-x-6 gap-y-2 text-sm">
              {details.map(([label, value]) => (
                <div key={label} className="contents">
                  <dt className="text-muted-foreground">{label}</dt>
                  <dd className="break-words tabular-nums">{value}</dd>
                </div>
              ))}
            </dl>
          </section>

          <section aria-labelledby="runs-title">
            <h2 id="runs-title" className="font-semibold">
              Runs on this pull request
            </h2>
            <ol className="mt-3">
              {timeline.map((run, index) => {
                const current = run.id === review.id;
                return (
                  <li key={run.id} className="relative flex gap-3 pb-5 last:pb-0">
                    {index < timeline.length - 1 && (
                      <span
                        aria-hidden="true"
                        className="absolute top-5 bottom-0 left-[5px] w-px bg-border"
                      />
                    )}
                    <span
                      aria-hidden="true"
                      className={cn(
                        "mt-1.5 size-[11px] shrink-0 rounded-full border-2 border-background",
                        run.status === "succeeded" && "bg-success",
                        run.status === "failed" && "bg-destructive",
                        run.status === "running" && "bg-info",
                        !["succeeded", "failed", "running"].includes(run.status) &&
                          "bg-muted-foreground/50",
                      )}
                    />
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-2 text-sm">
                        <StatusBadge value={run.status} />
                        {current ? (
                          <span className="font-mono text-xs">
                            {run.head_sha.slice(0, 7)}
                          </span>
                        ) : (
                          <Link
                            href={`/reviews/${run.id}`}
                            className="rounded-sm font-mono text-xs underline-offset-2 hover:underline"
                          >
                            {run.head_sha.slice(0, 7)}
                            <span className="sr-only">, open this review</span>
                          </Link>
                        )}
                        {current && <Badge variant="outline">This review</Badge>}
                        <span className="text-xs text-muted-foreground">
                          <TimeAgo value={run.created_at} />
                        </span>
                      </div>
                      <p className="mt-1 text-xs text-muted-foreground">
                        {run.finding_count}{" "}
                        {run.finding_count === 1 ? "finding" : "findings"} ·{" "}
                        {run.agent ?? "no agent yet"}
                        {run.model && ` (${run.model})`}
                        {formatDuration(run.created_at, run.finished_at) &&
                          ` · ${formatDuration(run.created_at, run.finished_at)}`}
                      </p>
                      {explainReview(run) && (
                        <p
                          className={cn(
                            "mt-1 text-xs",
                            run.status === "failed"
                              ? "text-destructive-foreground"
                              : "text-muted-foreground",
                          )}
                        >
                          {explainReview(run)?.title}
                        </p>
                      )}
                    </div>
                  </li>
                );
              })}
            </ol>
          </section>
        </TabsPanel>
      </Tabs>
    </>
  );
}
