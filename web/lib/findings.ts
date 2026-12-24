import { type Finding, SEVERITIES } from "@/lib/types";

export const severityRank = (finding: Finding) =>
  SEVERITIES.indexOf(finding.severity);

export function groupFindings(findings: Finding[]) {
  const groups = new Map<string, Finding[]>();
  for (const finding of findings) {
    groups.set(finding.path, [...(groups.get(finding.path) ?? []), finding]);
  }
  return [...groups]
    .map(([path, list]) => ({
      path,
      findings: list,
      worst: SEVERITIES[Math.min(...list.map(severityRank))],
    }))
    .sort(
      (a, b) =>
        SEVERITIES.indexOf(a.worst) - SEVERITIES.indexOf(b.worst) ||
        a.path.localeCompare(b.path),
    );
}

export const fileAnchor = (index: number) => `file-${index}`;

/** "3 findings, 1 critical": the count, then how many have the worst severity. */
export function findingsHeadline(findings: Finding[]) {
  if (findings.length === 0) return "No findings";
  const worst = SEVERITIES[Math.min(...findings.map(severityRank))];
  const count = findings.filter((f) => f.severity === worst).length;
  return `${findings.length} ${findings.length === 1 ? "finding" : "findings"}, ${count} ${worst}`;
}

export function severityCounts(findings: Finding[]) {
  return SEVERITIES.map((severity) => ({
    severity,
    count: findings.filter((f) => f.severity === severity).length,
  }))
    .filter(({ count }) => count > 0)
    .map(({ severity, count }) => `${count} ${severity}`)
    .join(", ");
}
