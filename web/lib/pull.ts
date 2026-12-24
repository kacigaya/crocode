import { explainReview } from "./failure";
import { severityCounts } from "./findings";
import type {
  Assessment,
  Finding,
  Installation,
  PullDetail,
  Review,
  Sast,
} from "./types";

export const requestNotices: Record<string, string> = {
  queued:
    "Review requested. CroCode reviews the current head commit, also on drafts.",
  active: "A review of the current head commit is already queued or running.",
};
export const requestErrors: Record<string, string> = {
  forbidden: "Only an account owner or organization admin can request reviews.",
  missing:
    "The CroCode app cannot access this repository. Add the repository to the installation on GitHub, then try again.",
  conflict:
    "CroCode cannot review this pull request now. Reviews may be off, the pull request may be closed, or a cancelled run may still be stopping. Try again in a minute.",
  api: "Cannot reach the CroCode API or GitHub. Try again.",
};

export const validRepo = (repo: string) =>
  /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repo) &&
  !repo.split("/").some((part) => part === "." || part === "..");

export const validPullNumber = (value: string) => /^[1-9]\d{0,8}$/.test(value);

export const pullPath = (
  installationId: number | string,
  repo: string,
  number: number,
) => `/pulls/${installationId}/${repo}/${number}`;

export const canRequestReviews = (installation: Installation) =>
  installation.can_admin &&
  installation.settings.enabled &&
  !installation.suspended;

export const shortSha = (sha: string) => sha.slice(0, 7);

export type PullNotice = {
  kind: "none" | "active" | "outdated" | "failed" | "stopped";
  title: string;
  detail: string;
};

export function pickReviews(reviews: Review[], headSha: string | undefined) {
  const succeeded = reviews.filter((review) => review.status === "succeeded");
  const ofHead = (review: Review) => review.head_sha === headSha;
  return {
    latest: reviews.find(ofHead) ?? reviews.at(0),
    shown: succeeded.find(ofHead) ?? succeeded.at(0),
    succeeded: succeeded.length,
  };
}

export function pullNotice(
  latest: Review | undefined,
  shown: Review | undefined,
  pull: PullDetail | null,
): PullNotice | null {
  if (!latest)
    return {
      kind: "none",
      title: "No review yet",
      detail: "CroCode has not reviewed this pull request.",
    };
  const sha = shortSha(latest.head_sha);
  const from =
    shown && shown.id !== latest.id
      ? ` The findings below are from ${shortSha(shown.head_sha)}.`
      : "";
  if (latest.status === "queued" || latest.status === "running")
    return {
      kind: "active",
      title: `A review of ${sha} is ${latest.status}`,
      detail: `Reload the page to follow it.${from}`,
    };
  if (pull?.state === "open" && pull.head_sha !== latest.head_sha)
    return {
      kind: "outdated",
      title: "The branch has newer commits",
      detail: `${latest.status === "succeeded" ? `The newest review covers ${sha}.` : `The review of ${sha} ${latest.status === "failed" ? "failed" : `was ${latest.status}`}.`} The branch is now at ${shortSha(pull.head_sha)}.${from}`,
    };
  if (latest.status === "skipped")
    return {
      kind: "stopped",
      title: `The review of ${sha} was skipped`,
      detail: `Review policy skipped this commit.${from}`,
    };
  const reason = explainReview(latest);
  return (
    reason && {
      kind: latest.status === "failed" ? "failed" : "stopped",
      title: reason.title,
      detail: `${reason.detail}${reason.action && ` ${reason.action}`}${from}`,
    }
  );
}

export function pullVerdict(
  findings: Finding[],
  assessment: Assessment | null,
  open: boolean,
): { title: string; detail: string } {
  if (findings.length > 0)
    return {
      title: `${findings.length} ${findings.length === 1 ? "finding" : "findings"}${open ? " to resolve" : ""}`,
      detail: `${severityCounts(findings)}.`,
    };
  if (!assessment)
    return {
      title: "No findings",
      detail: "Read the full review to see what CroCode did not check.",
    };
  if (assessment.gaps.length > 0)
    return {
      title: "Manual review needed",
      detail: "CroCode found nothing, but it did not check everything.",
    };
  return {
    title: "No findings",
    detail: "CroCode found no defects in the reviewed files.",
  };
}

function ciText(ci: Assessment["ci"]) {
  if (!ci) return "Unknown";
  const total = ci.passed + ci.failed + ci.running;
  if (total === 0) return "None";
  if (ci.failed > 0) return `${ci.failed} of ${total} failed`;
  if (ci.running > 0) return `${ci.running} of ${total} running`;
  return `${total} passed`;
}

function scanText({ status, results }: Sast) {
  if (status === null) return "Did not run";
  if (status === "failed") return "Failed";
  if (status === "timed_out") return "Timed out";
  const count = `${results.length} ${results.length === 1 ? "result" : "results"}`;
  return status === "partial" ? `${count}, incomplete` : count;
}

export function pullFacts(
  assessment: Assessment | null,
  sast: Sast,
): [string, string][] {
  const scan: [string, string] = ["Static analysis", scanText(sast)];
  if (!assessment) return [scan];
  return [
    [
      "Files reviewed",
      `${assessment.files_included} of ${assessment.files_total}`,
    ],
    ["CI checks at review time", ciText(assessment.ci)],
    scan,
    [
      "Confidence (agent estimate)",
      assessment.confidence === null
        ? "Not reported"
        : `${assessment.confidence} of 100`,
    ],
  ];
}
