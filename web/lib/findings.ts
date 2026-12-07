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
