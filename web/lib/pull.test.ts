import { describe, expect, test } from "bun:test";
import {
  pickReviews,
  pullFacts,
  pullNotice,
  pullVerdict,
  validPullNumber,
  validRepo,
} from "./pull";
import type { Assessment, Finding, PullDetail, Review } from "./types";

const review = (id: string, status: Review["status"], error = ""): Review =>
  ({ id, status, error, head_sha: `${id}${id}${id}${id}`.slice(0, 40) }) as Review;
const pull = (head_sha: string, state: PullDetail["state"] = "open") =>
  ({ head_sha, state }) as PullDetail;
const assessment = (change: Partial<Assessment> = {}): Assessment => ({
  gaps: [],
  files_included: 12,
  files_total: 12,
  ci: { passed: 9, failed: 0, running: 0 },
  confidence: 82,
  ...change,
});
const finding = (severity: Finding["severity"]) => ({ severity }) as Finding;

describe("pullNotice", () => {
  const done = review("aaaaaaa", "succeeded");
  const kind = (...args: Parameters<typeof pullNotice>) =>
    pullNotice(...args)?.kind ?? null;

  test("is silent when the newest review covers the branch", () => {
    expect(kind(done, done, pull(done.head_sha))).toBeNull();
    expect(kind(done, done, null)).toBeNull();
  });
  test("reports newer commits only on open pull requests", () => {
    const notice = pullNotice(done, done, pull("bbbbbbbbbb"));
    expect(notice?.kind).toBe("outdated");
    expect(notice?.detail).toContain("now at bbbbbbb.");
    expect(notice?.detail).not.toContain("findings below");
    expect(kind(done, done, pull("bbbbbbbbbb", "merged"))).toBeNull();
  });
  test("names the older review that the findings come from", () => {
    const failed = review("bbbbbbb", "failed", "agent timed out after 900s");
    const notice = pullNotice(failed, done, pull(failed.head_sha));
    expect(notice?.kind).toBe("failed");
    expect(notice?.title).toBe("The agent took too long");
    expect(notice?.detail).toContain("The findings below are from aaaaaaa.");
  });
  test("does not say that a review without a result covers its commit", () => {
    const detail = (status: Review["status"]) =>
      pullNotice(review("b", status), done, pull("cccccccc"))?.detail;
    expect(detail("failed")).toStartWith("The review of bbbb failed.");
    expect(detail("skipped")).toStartWith("The review of bbbb was skipped.");
    expect(detail("cancelled")).toStartWith("The review of bbbb was cancelled.");
  });
  test("puts an active review before newer commits", () => {
    expect(kind(review("b", "running"), done, pull("cccccccc"))).toBe("active");
    expect(kind(review("b", "queued"), undefined, null)).toBe("active");
  });
  test("covers skipped, cancelled, and missing reviews", () => {
    const skipped = review("b", "skipped");
    expect(kind(skipped, undefined, pull(skipped.head_sha))).toBe("stopped");
    const cancelled = review("b", "cancelled", "superseded");
    expect(kind(cancelled, undefined, null)).toBe("stopped");
    expect(kind(undefined, undefined, pull("b"))).toBe("none");
  });
});

test("prefers the reviews of the branch head after a force push", () => {
  const [a, b] = [review("aaaaaaa", "succeeded"), review("bbbbbbb", "succeeded")];
  expect(pickReviews([b, a], a.head_sha)).toEqual({
    latest: a,
    shown: a,
    succeeded: 2,
  });
  expect(pickReviews([b, a], "ccccccc")).toMatchObject({ latest: b, shown: b });
  expect(pickReviews([b, a], undefined)).toMatchObject({ latest: b, shown: b });
  const failed = review("aaaaaaa", "failed");
  expect(pickReviews([b, failed], failed.head_sha)).toMatchObject({
    latest: failed,
    shown: b,
  });
  expect(pickReviews([], "a")).toEqual({
    latest: undefined,
    shown: undefined,
    succeeded: 0,
  });
});

describe("pullVerdict", () => {
  test("asks to resolve findings on open pull requests only", () => {
    const findings = [finding("low"), finding("high")];
    expect(pullVerdict(findings, assessment(), true)).toEqual({
      title: "2 findings to resolve",
      detail: "1 high, 1 low.",
    });
    expect(pullVerdict([finding("low")], null, false).title).toBe("1 finding");
  });
  test("does not call a review with gaps clean", () => {
    const gaps = ["OpenGrep timed out"];
    expect(pullVerdict([], assessment({ gaps }), true).title).toBe(
      "Manual review needed",
    );
    expect(pullVerdict([], assessment(), true).title).toBe("No findings");
    expect(pullVerdict([], null, true).detail).toContain("did not check");
  });
});

describe("pullFacts", () => {
  const scan = { status: "completed", results: [] } as const;
  const facts = (change: Partial<Assessment>) =>
    Object.fromEntries(
      pullFacts(assessment(change), { ...scan, results: [] }),
    );
  test("shows only stored facts for older reviews", () => {
    expect(pullFacts(null, { ...scan, results: [] })).toEqual([
      ["Static analysis", "0 results"],
    ]);
  });
  test("puts failed CI checks before running ones", () => {
    const ci = (passed: number, failed: number, running: number) =>
      facts({ ci: { passed, failed, running } })["CI checks at review time"];
    expect(ci(9, 0, 0)).toBe("9 passed");
    expect(ci(7, 1, 1)).toBe("1 of 9 failed");
    expect(ci(7, 0, 2)).toBe("2 of 9 running");
    expect(ci(0, 0, 0)).toBe("None");
    expect(facts({ ci: null })["CI checks at review time"]).toBe("Unknown");
  });
  test("keeps a zero confidence score", () => {
    const label = "Confidence (agent estimate)";
    expect(facts({ confidence: 0 })[label]).toBe("0 of 100");
    expect(facts({ confidence: null })[label]).toBe("Not reported");
  });
});

test("rejects unsafe route parts", () => {
  expect(validRepo("acme/api.rs")).toBe(true);
  for (const repo of ["../api", "acme/..", "acme/a%2Fb", "acme", "a/b/c"])
    expect(validRepo(repo)).toBe(false);
  expect(validPullNumber("42")).toBe(true);
  for (const value of ["0", "-1", "1e3", "1234567890", ""])
    expect(validPullNumber(value)).toBe(false);
});
