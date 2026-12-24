import { AlertTriangle } from "lucide-react";
import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import { ActivityChart } from "@/components/activity-chart";
import { AgentHealthTable, agentSummary } from "@/components/agent-health";
import { Disclosure } from "@/components/disclosure";
import { FindingsBreakdown } from "@/components/findings-breakdown";
import { OpenPullsTable } from "@/components/open-pulls-table";
import { PullsSection } from "@/components/pulls-section";
import { ReviewsTable } from "@/components/reviews-table";
import { ShowMore } from "@/components/show-more";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { api, optionalApi } from "@/lib/api";
import { formatSeconds, validCursor, validInstallationId } from "@/lib/format";
import {
  type Agents,
  type Installation,
  type OpenPull,
  type OpenPulls,
  type Review,
  type Stats,
} from "@/lib/types";

export const metadata: Metadata = { title: "Installation" };
const requestNotices: Record<string, string> = {
  queued:
    "Review requested. CroCode reviews the current head commit, also on drafts.",
  active: "A review of the current head commit is already queued or running.",
};
const requestErrors: Record<string, string> = {
  forbidden: "Only an account owner or organization admin can request reviews.",
  conflict:
    "CroCode cannot review this pull request now. Reviews may be off, the pull request may be closed, or a cancelled run may still be stopping. Try again in a minute.",
  api: "Cannot reach the CroCode API or GitHub. Try again.",
};
const PAGE_SIZE = 20;

export default async function InstallationPage({
  params,
  searchParams,
}: {
  params: Promise<{ id: string }>;
  searchParams: Promise<{
    before?: string;
    requested?: string;
    request_error?: string;
  }>;
}) {
  const { id } = await params;
  const { before, requested, request_error } = await searchParams;
  if (
    !validInstallationId(id) ||
    (before !== undefined && !validCursor(before))
  )
    notFound();
  const query = new URLSearchParams({
    limit: String(PAGE_SIZE),
    ...(before ? { before } : {}),
  });
  const [installation, reviews, stats, pulls, agents] = await Promise.all([
    api<Installation>(`/api/v1/installations/${id}`),
    api<Review[]>(`/api/v1/installations/${id}/reviews?${query}`),
    api<Stats>(`/api/v1/installations/${id}/stats`),
    optionalApi<OpenPulls>(`/api/v1/installations/${id}/pulls`),
    optionalApi<Agents>("/api/v1/agents"),
  ]);
  const webUrl = (
    process.env.GITHUB_WEB_URL?.trim() || "https://github.com"
  ).replace(/\/$/, "");
  const oldest = reviews.at(-1)?.created_at;
  const finished = stats.succeeded + stats.failed;
  const attention =
    pulls?.pulls.filter((p) => !p.review || p.review.status === "failed") ??
    [];
  const canRequest =
    installation.can_admin &&
    installation.settings.enabled &&
    !installation.suspended;
  const pullsTable = (list: OpenPull[]) =>
    list.length > 0 && (
      <ShowMore total={list.length}>
        <OpenPullsTable
          pulls={list}
          webUrl={webUrl}
          installationId={installation.id}
          canRequest={canRequest}
        />
      </ShowMore>
    );
  const openCount = pulls
    ? `${pulls.pulls.length}${pulls.truncated ? "+" : ""}`
    : "";
  const figures = [
    {
      label: "Reviews",
      value: stats.reviews,
      hint:
        stats.in_progress > 0
          ? `${stats.in_progress} queued or running`
          : `${stats.pull_requests} pull ${stats.pull_requests === 1 ? "request" : "requests"} in ${stats.repositories} ${stats.repositories === 1 ? "repository" : "repositories"}`,
    },
    {
      label: "Succeeded",
      value: finished
        ? `${Math.round((stats.succeeded / finished) * 100)}%`
        : "–",
      hint: `${stats.succeeded} of ${finished} finished`,
    },
    {
      label: "Median review time",
      value: formatSeconds(stats.median_duration_secs) ?? "–",
      hint: "From push to result",
    },
    {
      label: "Findings",
      value: stats.findings,
      hint: `${stats.published} posted on GitHub`,
    },
  ];
  const summary = agentSummary(agents);
  const olderLink = reviews.length === PAGE_SIZE && oldest && (
    <Button
      variant="outline"
      size="sm"
      render={
        <Link
          href={`/installations/${id}?${new URLSearchParams({ before: oldest })}#reviews`}
        />
      }
    >
      Load older reviews
    </Button>
  );

  return (
    <div className="space-y-14">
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

      {pulls === null ? (
        <Alert variant="warning">
          <AlertTriangle aria-hidden="true" />
          <AlertTitle>Cannot load open pull requests</AlertTitle>
          <AlertDescription>
            GitHub did not answer. Reload the page to try again. Review data is
            not affected.
          </AlertDescription>
        </Alert>
      ) : (
        <PullsSection
          openCount={openCount}
          attention={{
            title:
              pulls.pulls.length === 0
                ? "No open pull requests"
                : attention.length === 0
                  ? "Nothing needs attention"
                  : `${attention.length} pull ${attention.length === 1 ? "request needs" : "requests need"} attention`,
            description:
              pulls.pulls.length === 0
                ? `Open a pull request in a repository of ${installation.account_login}. CroCode reviews it when reviews are on.`
                : attention.length === 0
                  ? "Every open pull request has a review that did not fail."
                  : "They have no review, or the review failed.",
            content: pullsTable(attention),
          }}
          open={{
            title: `${openCount} open pull ${openCount === "1" ? "request" : "requests"}`,
            description: pulls.truncated
              ? `GitHub returned the ${pulls.pulls.length} most recently updated pull requests that you can access.`
              : "Live from GitHub, last updated first, with the newest CroCode review of each.",
            content: pullsTable(pulls.pulls),
          }}
        />
      )}

      <section
        id="reviews"
        aria-labelledby="reviews-title"
        className="scroll-mt-20 space-y-2 md:scroll-mt-6"
      >
        <h2 id="reviews-title" className="text-lg font-semibold">
          {before ? "Older reviews" : "Recent reviews"}
        </h2>
        {reviews.length === 0 ? (
          <div className="space-y-3">
            <p className="text-pretty text-sm text-muted-foreground">
              {before
                ? `No older reviews. CroCode keeps reviews for ${stats.days} days.`
                : installation.settings.enabled
                  ? "No reviews yet. Open or update a pull request in a repository where the app is installed."
                  : "No reviews yet. Reviews are off. Turn them on in Settings to review new pull requests."}
            </p>
            {!before && !installation.settings.enabled && (
              <Button
                variant="outline"
                size="sm"
                render={<Link href={`/installations/${id}/settings`} />}
              >
                Open settings
              </Button>
            )}
          </div>
        ) : before ? (
          <div className="-mx-2.5">
            <ReviewsTable reviews={reviews} />
          </div>
        ) : (
          <ShowMore total={reviews.length} after={olderLink}>
            <ReviewsTable reviews={reviews} />
          </ShowMore>
        )}
        {before && (
          <div className="flex flex-wrap gap-2">
            <Button
              variant="outline"
              size="sm"
              render={<Link href={`/installations/${id}`} />}
            >
              Back to latest
            </Button>
            {olderLink}
          </div>
        )}
      </section>

      <section aria-labelledby="activity-title" className="space-y-6">
        <h2 id="activity-title" className="text-lg font-semibold">
          Last {stats.days} days
        </h2>
        <dl className="grid grid-cols-2 gap-6 lg:grid-cols-4">
          {figures.map((figure) => (
            <div key={figure.label}>
              <dt className="text-sm text-muted-foreground">{figure.label}</dt>
              <dd className="text-2xl font-semibold tabular-nums">
                {figure.value}
              </dd>
              <dd className="text-xs tabular-nums text-muted-foreground">
                {figure.hint}
              </dd>
            </div>
          ))}
        </dl>
        <div className="grid items-start gap-x-14 gap-y-10 lg:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
          <div className="min-w-0 space-y-5">
            <h3 className="text-sm font-medium">Reviews per day (UTC)</h3>
            <ActivityChart daily={stats.daily} />
          </div>
          <div className="min-w-0 space-y-3">
            <h3 className="text-sm font-medium">Findings by severity</h3>
            <FindingsBreakdown stats={stats} />
          </div>
        </div>
      </section>

      <section aria-labelledby="agents-title">
        <Disclosure
          summary={
            <>
              <h2 id="agents-title" className="text-lg font-semibold">
                Agents
              </h2>
              {summary.available && (
                <span className="text-muted-foreground">
                  {summary.available}
                </span>
              )}
              {summary.unavailable && (
                <span className="text-destructive-foreground">
                  {summary.unavailable}
                </span>
              )}
            </>
          }
        >
          <p className="mb-2 max-w-prose text-pretty text-sm text-muted-foreground">
            Harness is the last model list check in the sandbox. It does not
            test credentials. Usage covers the last {stats.days} days, as each
            CLI reports it.
          </p>
          <div className="-mx-2.5">
            <AgentHealthTable
              agents={agents}
              usage={stats.agents ?? []}
              days={stats.days}
            />
          </div>
        </Disclosure>
      </section>
    </div>
  );
}
