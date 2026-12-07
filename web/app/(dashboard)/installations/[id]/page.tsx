import { AlertTriangle, GitPullRequest, History } from "lucide-react";
import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import { ActivityChart } from "@/components/activity-chart";
import { AgentHealthTable } from "@/components/agent-health";
import { FindingsBreakdown } from "@/components/findings-breakdown";
import { OpenPullsTable } from "@/components/open-pulls-table";
import { StatGrid } from "@/components/page-header";
import { ReviewsTable } from "@/components/reviews-table";
import { severityColor } from "@/components/status-badge";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardDescription,
  CardFooter,
  CardHeader,
  CardPanel,
  CardTitle,
} from "@/components/ui/card";
import {
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "@/components/ui/empty";
import { Meter } from "@/components/ui/meter";
import { Tabs, TabsList, TabsPanel, TabsTab } from "@/components/ui/tabs";
import { api, optionalApi } from "@/lib/api";
import { formatSeconds, validCursor, validInstallationId } from "@/lib/format";
import {
  type Agents,
  type Installation,
  type OpenPull,
  type OpenPulls,
  type Review,
  SEVERITIES,
  type Stats,
} from "@/lib/types";
import { cn } from "@/lib/utils";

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
  const severity = new Map(stats.severity.map((s) => [s.name, s.count]));

  const canRequest =
    installation.can_admin &&
    installation.settings.enabled &&
    !installation.suspended;
  const pullsPanel = (list: OpenPull[], title: string, description: string) =>
    pulls === null ? (
      <div className="p-4 sm:p-5">
        <Alert variant="warning">
          <AlertTriangle />
          <AlertTitle>Cannot load open pull requests</AlertTitle>
          <AlertDescription>
            GitHub did not answer. Reload the page to try again. Review data is
            not affected.
          </AlertDescription>
        </Alert>
      </div>
    ) : list.length === 0 ? (
      <Empty className="py-10">
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <GitPullRequest aria-hidden="true" />
          </EmptyMedia>
          <EmptyTitle className="text-base">{title}</EmptyTitle>
          <EmptyDescription>{description}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    ) : (
      <OpenPullsTable
        pulls={list}
        webUrl={webUrl}
        installationId={installation.id}
        canRequest={canRequest}
      />
    );

  return (
    <>
      <StatGrid
        label={`Review statistics, last ${stats.days} days`}
        className="lg:grid-cols-5"
        stats={[
          {
            label: "Open pull requests",
            value: pulls
              ? `${pulls.pulls.length}${pulls.truncated ? "+" : ""}`
              : "–",
            hint: pulls
              ? attention.length > 0
                ? `${attention.length} need attention`
                : "None need attention"
              : "GitHub did not answer",
          },
          {
            label: `Reviews, ${stats.days} days`,
            value: stats.reviews,
            hint: `${stats.pull_requests} pull ${stats.pull_requests === 1 ? "request" : "requests"} in ${stats.repositories} ${stats.repositories === 1 ? "repository" : "repositories"}`,
          },
          {
            label: "Success rate",
            value: finished
              ? `${Math.round((stats.succeeded / finished) * 100)}%`
              : "–",
            extra: finished > 0 && (
              <Meter
                value={stats.succeeded}
                max={finished}
                aria-label="Succeeded reviews"
                className="[&_[data-slot=meter-indicator]]:bg-success [&_[data-slot=meter-track]]:h-1.5 [&_[data-slot=meter-track]]:rounded-full"
              />
            ),
            hint: `${stats.succeeded} of ${finished} finished`,
          },
          {
            label: `Findings, ${stats.days} days`,
            value: stats.findings,
            extra: stats.findings > 0 && (
              <div
                aria-hidden="true"
                className="flex h-1.5 gap-0.5 overflow-hidden rounded-full"
              >
                {SEVERITIES.map((s) =>
                  severity.get(s) ? (
                    <div
                      key={s}
                      className={cn("h-full", severityColor[s])}
                      style={{ flexGrow: severity.get(s) }}
                    />
                  ) : null,
                )}
              </div>
            ),
            hint: `${stats.published} posted on GitHub`,
          },
          {
            label: "Median review time",
            value: formatSeconds(stats.median_duration_secs) ?? "–",
            hint:
              stats.in_progress > 0
                ? `${stats.in_progress} queued or running`
                : "From push to result",
          },
        ]}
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

      <Card render={<section aria-labelledby="work-title" />} className="overflow-hidden">
        <h2 id="work-title" className="sr-only">
          Pull requests and reviews
        </h2>
        <Tabs defaultValue={before ? "reviews" : "attention"} className="gap-0">
          <TabsList
            variant="underline"
            className="w-full max-w-full justify-start overflow-x-auto border-b px-2 sm:px-3"
          >
            <TabsTab value="attention" className="grow-0">
              Needs attention
              <span className="tabular-nums text-muted-foreground">
                {pulls ? attention.length : "–"}
              </span>
            </TabsTab>
            <TabsTab value="open" className="grow-0">
              All open
              <span className="tabular-nums text-muted-foreground">
                {pulls ? `${pulls.pulls.length}${pulls.truncated ? "+" : ""}` : "–"}
              </span>
            </TabsTab>
            <TabsTab value="reviews" className="grow-0">
              {before ? "Older reviews" : "Recent reviews"}
            </TabsTab>
          </TabsList>
          <TabsPanel value="attention" keepMounted>
            {pullsPanel(
              attention,
              "Nothing needs attention",
              "Every open pull request has a review that did not fail.",
            )}
            {pulls && pulls.pulls.length > 0 && (
              <CardFooter className="border-t px-4 py-3 text-xs text-muted-foreground sm:px-5">
                Open pull requests with no review or a failed review. Live from
                GitHub, last updated first.
              </CardFooter>
            )}
          </TabsPanel>
          <TabsPanel value="open" keepMounted>
            {pullsPanel(
              pulls?.pulls ?? [],
              "No open pull requests",
              `Open a pull request in a repository of ${installation.account_login}. CroCode reviews it when reviews are on.`,
            )}
            {pulls && pulls.pulls.length > 0 && (
              <CardFooter className="border-t px-4 py-3 text-xs text-muted-foreground sm:px-5">
                {pulls.truncated
                  ? `GitHub returned the ${pulls.pulls.length} most recently updated pull requests that you can access.`
                  : "Live from GitHub, last updated first, with the newest CroCode review of each."}
              </CardFooter>
            )}
          </TabsPanel>
          <TabsPanel value="reviews" keepMounted>
            {reviews.length === 0 ? (
              <Empty className="py-10">
                <EmptyHeader>
                  <EmptyMedia variant="icon">
                    <History aria-hidden="true" />
                  </EmptyMedia>
                  <EmptyTitle className="text-base">
                    {before ? "No older reviews" : "No reviews yet"}
                  </EmptyTitle>
                  <EmptyDescription>
                    {before
                      ? `CroCode keeps reviews for ${stats.days} days.`
                      : installation.settings.enabled
                        ? "Open or update a pull request in a repository where the app is installed."
                        : "Reviews are off. Turn them on in Settings to review new pull requests."}
                  </EmptyDescription>
                </EmptyHeader>
                {!before && !installation.settings.enabled && (
                  <EmptyContent>
                    <Button
                      variant="outline"
                      render={<Link href={`/installations/${id}/settings`} />}
                    >
                      Open settings
                    </Button>
                  </EmptyContent>
                )}
              </Empty>
            ) : (
              <ReviewsTable reviews={reviews} />
            )}
            {((reviews.length === PAGE_SIZE && oldest) || before) && (
              <CardFooter className="flex-row flex-wrap gap-2 border-t px-4 py-3 sm:px-5">
                {before && (
                  <Button
                    variant="outline"
                    size="sm"
                    render={<Link href={`/installations/${id}`} />}
                  >
                    Back to latest
                  </Button>
                )}
                {reviews.length === PAGE_SIZE && oldest && (
                <Button
                  variant="outline"
                  size="sm"
                  render={
                    <Link
                      href={`/installations/${id}?${new URLSearchParams({ before: oldest })}`}
                    />
                  }
                >
                  Load older reviews
                </Button>
                )}
              </CardFooter>
            )}
          </TabsPanel>
        </Tabs>
      </Card>

      <div className="grid items-start gap-6 lg:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
        <Card>
          <CardHeader className="p-4 pb-3 sm:p-5 sm:pb-3">
            <CardTitle render={<h2 />} className="text-sm">
              Reviews per day
            </CardTitle>
            <CardDescription>
              Last {stats.days} days, in UTC. Red shows failed reviews.
            </CardDescription>
          </CardHeader>
          <CardPanel className="p-4 pt-0 sm:p-5 sm:pt-0">
            <ActivityChart daily={stats.daily} />
          </CardPanel>
        </Card>
        <Card>
          <CardHeader className="p-4 pb-3 sm:p-5 sm:pb-3">
            <CardTitle render={<h2 />} className="text-sm">
              Findings by severity
            </CardTitle>
            <CardDescription>
              Last {stats.days} days.
            </CardDescription>
          </CardHeader>
          <CardPanel className="p-4 pt-0 sm:p-5 sm:pt-0">
            <FindingsBreakdown stats={stats} />
          </CardPanel>
        </Card>
      </div>

      <Card className="overflow-hidden">
        <CardHeader className="border-b p-4 sm:p-5">
          <CardTitle render={<h2 />} className="text-sm">
            Agents
          </CardTitle>
          <CardDescription>
            Harness is the last model list check in the sandbox. It does not
            test credentials. Usage covers the last {stats.days} days, as each
            CLI reports it.
          </CardDescription>
        </CardHeader>
        <AgentHealthTable
          agents={agents}
          usage={stats.agents ?? []}
          days={stats.days}
        />
      </Card>
    </>
  );
}
