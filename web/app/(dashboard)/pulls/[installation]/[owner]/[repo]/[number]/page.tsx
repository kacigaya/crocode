import { AlertTriangle, ExternalLink, Info } from "lucide-react";
import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import { PageHeader } from "@/components/page-header";
import { PullFindings } from "@/components/pull-findings";
import { PullSummary } from "@/components/pull-summary";
import { RequestReviewButton } from "@/components/request-review-button";
import { ReviewControls } from "@/components/review-controls";
import { ReviewReport } from "@/components/review-report";
import { TimeAgo } from "@/components/time-ago";
import {
  Alert,
  AlertAction,
  AlertDescription,
  AlertTitle,
} from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { api } from "@/lib/api";
import { ApiError } from "@/lib/api-client";
import { validInstallationId } from "@/lib/format";
import {
  canRequestReviews,
  pullFacts,
  pullNotice,
  pullVerdict,
  requestErrors,
  requestNotices,
  shortSha,
  validPullNumber,
  validRepo,
} from "@/lib/pull";
import type {
  Installation,
  PullDetail,
  Review,
  ReviewDetail,
} from "@/lib/types";

export const metadata: Metadata = { title: "Pull request" };

async function livePull(path: string) {
  try {
    return await api<PullDetail>(path);
  } catch (error) {
    if (error instanceof ApiError) return null;
    throw error;
  }
}

export default async function PullRequestPage({
  params,
  searchParams,
}: {
  params: Promise<{
    installation: string;
    owner: string;
    repo: string;
    number: string;
  }>;
  searchParams: Promise<{ requested?: string; request_error?: string }>;
}) {
  const { installation: id, owner, repo: name, number } = await params;
  const { requested, request_error } = await searchParams;
  const repo = `${owner}/${name}`;
  if (!validInstallationId(id) || !validRepo(repo) || !validPullNumber(number))
    notFound();
  const [installation, pull] = await Promise.all([
    api<Installation>(`/api/v1/installations/${id}`),
    livePull(`/api/v1/installations/${id}/pulls/${repo}/${number}`),
  ]);
  const query = new URLSearchParams({ repo, pr: number, limit: "50" });
  if (pull?.repo_id) query.set("repo_id", String(pull.repo_id));
  const reviews = await api<Review[]>(
    `/api/v1/installations/${id}/reviews?${query}`,
  );
  const latest = reviews.at(0);
  const succeeded = reviews.filter((review) => review.status === "succeeded");
  const shown = succeeded.at(0);
  const detail = shown
    ? await api<ReviewDetail>(`/api/v1/reviews/${shown.id}`)
    : null;
  const webUrl = (
    process.env.GITHUB_WEB_URL?.trim() || "https://github.com"
  ).replace(/\/$/, "");
  const open = pull?.state === "open";
  const findings = detail?.findings.filter((f) => f.reported) ?? [];
  const notice = pullNotice(latest, shown, pull);
  const assessment = detail?.assessment ?? null;
  const verdict =
    detail && pullVerdict(findings, assessment, open);
  const request = open &&
    canRequestReviews(installation) &&
    notice?.kind !== "active" && (
      <RequestReviewButton
        installationId={installation.id}
        repo={repo}
        number={Number(number)}
        returnTo="pull"
      />
    );
  const cancel = latest &&
    notice?.kind === "active" &&
    installation.can_admin && (
      <ReviewControls id={latest.id} retry={false} cancel />
    );
  const action = cancel || (notice && request);

  return (
    <>
      <PageHeader
        crumbs={[
          {
            label: installation.account_login,
            href: `/installations/${installation.id}`,
          },
          { label: `${repo}#${number}` },
        ]}
        title={pull?.title ?? latest?.pr_title ?? `${repo}#${number}`}
        description={pull && <PullSummary pull={pull} />}
        actions={
          <>
            {!notice && request}
            <Button
              variant="outline"
              size="sm"
              render={<a href={`${webUrl}/${repo}/pull/${number}`} />}
            >
              View on GitHub
              <ExternalLink aria-hidden="true" />
            </Button>
          </>
        }
      />

      {request_error && requestErrors[request_error] && (
        <Alert variant="error" role="alert">
          <AlertDescription>{requestErrors[request_error]}</AlertDescription>
        </Alert>
      )}
      {!request_error && requested && requestNotices[requested] && (
        <Alert variant="success" role="status">
          <AlertDescription>{requestNotices[requested]}</AlertDescription>
        </Alert>
      )}
      {!pull && (
        <Alert variant="warning" role="status">
          <AlertTriangle aria-hidden="true" />
          <AlertTitle>Cannot load the pull request from GitHub</AlertTitle>
          <AlertDescription>
            This page cannot show if the branch has newer commits. Reload the
            page to try again.
          </AlertDescription>
        </Alert>
      )}
      {notice && (
        <Alert
          variant={
            notice.kind === "failed"
              ? "error"
              : notice.kind === "active" || notice.kind === "outdated"
                ? "info"
                : "default"
          }
          role="status"
        >
          {notice.kind === "failed" ? (
            <AlertTriangle aria-hidden="true" />
          ) : (
            <Info aria-hidden="true" />
          )}
          <AlertTitle>{notice.title}</AlertTitle>
          <AlertDescription>
            <p>
              {notice.detail}
              {latest &&
                (notice.kind === "failed" || notice.kind === "stopped") && (
                  <>
                    {" "}
                    <Link
                      href={`/reviews/${latest.id}`}
                      className="rounded-sm underline underline-offset-4 hover:text-foreground"
                    >
                      Open that review
                    </Link>
                  </>
                )}
            </p>
          </AlertDescription>
          {action && <AlertAction>{action}</AlertAction>}
        </Alert>
      )}

      {shown && detail && verdict && (
        <section aria-labelledby="result-title" className="space-y-5">
          <div>
            <h2
              id="result-title"
              className="text-xl font-semibold tabular-nums"
            >
              {verdict.title}
            </h2>
            <p className="mt-1 text-pretty text-sm tabular-nums text-muted-foreground">
              {verdict.detail} From the{" "}
              <Link
                href={`/reviews/${shown.id}`}
                className="rounded-sm underline underline-offset-4 hover:text-foreground"
              >
                full review of{" "}
                <span className="font-mono text-xs">
                  {shortSha(shown.head_sha)}
                </span>
              </Link>
              , <TimeAgo value={shown.created_at} />.
            </p>
          </div>
          {detail.summary && (
            <ReviewReport
              text={detail.summary}
              only="Summary"
              className="max-w-prose"
            />
          )}
          <dl className="grid grid-cols-2 gap-x-6 gap-y-4 lg:grid-cols-4">
            {pullFacts(
              assessment,
              detail.sast ?? { status: null, results: [] },
            ).map(([label, value]) => (
              <div key={label}>
                <dt className="text-xs text-muted-foreground">{label}</dt>
                <dd className="text-sm font-medium tabular-nums">{value}</dd>
              </div>
            ))}
          </dl>
          {assessment && assessment.gaps.length > 0 && (
            <div className="text-sm">
              <h3 className="font-medium">Not checked</h3>
              <ul className="mt-1 list-disc space-y-1 ps-5 text-muted-foreground">
                {assessment.gaps.map((gap) => (
                  <li key={gap}>{gap}</li>
                ))}
              </ul>
            </div>
          )}
          {findings.length > 0 && (
            <PullFindings
              findings={findings}
              files={detail.files ?? []}
              blobUrl={`${webUrl}/${repo}/blob/${shown.head_sha}`}
              showHistory={succeeded.length > 1}
            />
          )}
        </section>
      )}
    </>
  );
}
