import { expect, test } from "bun:test";
import { groupFindings } from "./findings";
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
