import { expect, test } from "bun:test";
import { findingsHeadline, groupFindings, severityCounts } from "./findings";
import type { Finding, Severity } from "./types";

const finding = (path: string, severity: Severity): Finding => ({
  id: `${path}:${severity}`,
  path,
  start_line: null,
  line: 1,
  severity,
  category: "correctness",
  title: "Title",
  body: "Body",
  suggestion: null,
  published: false,
  reported: true,
  review_count: 1,
  posted: false,
});

test("groups findings by file, worst severity first, then path", () => {
  const groups = groupFindings([
    finding("b.rs", "low"),
    finding("a.rs", "medium"),
    finding("c.rs", "low"),
    finding("c.rs", "high"),
  ]);
  expect(groups.map((g) => [g.path, g.worst, g.findings.length])).toEqual([
    ["c.rs", "high", 2],
    ["a.rs", "medium", 1],
    ["b.rs", "low", 1],
  ]);
});

test("headline counts findings and names the worst severity", () => {
  expect(findingsHeadline([])).toBe("No findings");
  expect(findingsHeadline([finding("a.rs", "low")])).toBe("1 finding, 1 low");
  expect(
    findingsHeadline([
      finding("a.rs", "low"),
      finding("b.rs", "high"),
      finding("c.rs", "high"),
    ]),
  ).toBe("3 findings, 2 high");
});

test("lists severity counts, worst first", () => {
  expect(
    severityCounts([finding("a", "low"), finding("b", "high"), finding("c", "low")]),
  ).toBe("1 high, 2 low");
});
