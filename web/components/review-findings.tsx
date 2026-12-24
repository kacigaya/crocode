"use client";

import { ReviewReport } from "@/components/review-report";

import { DEFAULT_THEMES } from "@pierre/diffs";
import {
  type DiffLineAnnotation,
  type FileDiffOptions,
  MultiFileDiff,
  PatchDiff,
} from "@pierre/diffs/react";
import { Radio } from "@base-ui/react/radio";
import { RadioGroup } from "@base-ui/react/radio-group";
import { useMemo, useState } from "react";
import { severityColor, StatusBadge } from "@/components/status-badge";
import { useIsDark } from "@/components/theme-toggle";
import { Badge } from "@/components/ui/badge";
import {
  SegmentedControl,
  SegmentedControlItem,
} from "@/components/ui/segmented-control";
import { fileAnchor, groupFindings, severityRank } from "@/lib/findings";
import { filePatch, newSideLines } from "@/lib/patch";
import {
  SEVERITIES,
  type Finding,
  type ReviewFile,
  type Severity,
} from "@/lib/types";
import { cn } from "@/lib/utils";

/** Dark diffs use the page color instead of the theme's black. */
export const diffBackground = {
  "--diffs-dark-bg": "var(--background)",
} as React.CSSProperties;

export type ThemeType = "system" | "light" | "dark";

export const diffOptions = (themeType: ThemeType) =>
  ({
    theme: DEFAULT_THEMES,
    themeType,
    diffStyle: "unified",
    overflow: "wrap",
    lineDiffType: "word",
  }) as const;

type Filter = Severity | "all";

const severityEdge: Record<Severity, string> = {
  critical: "border-s-destructive",
  high: "border-s-destructive/70",
  medium: "border-s-warning",
  low: "border-s-info",
  info: "border-s-muted-foreground/50",
};

/**
 * Findings grouped by file. A file with a stored patch shows its PR diff with
 * each finding under its line, like a GitHub review. Other findings show as a
 * plain list.
 */
export function ReviewFindings({
  findings,
  files,
}: {
  findings: Finding[];
  files: ReviewFile[];
}) {
  const dark = useIsDark();
  const themeType: ThemeType = dark === null ? "system" : dark ? "dark" : "light";
  const [filter, setFilter] = useState<Filter>("all");
  const patches = new Map(files.map((f) => [f.path, f.patch]));
  const present = SEVERITIES.map((severity) => ({
    severity,
    count: findings.filter((f) => f.severity === severity).length,
  })).filter(({ count }) => count > 0);
  return (
    <div className="space-y-4">
      {present.length > 1 && (
        <SegmentedControl
          size="sm"
          aria-label="Show findings by severity"
          className="max-w-full justify-start overflow-x-auto"
          render={
            <RadioGroup
              value={filter}
              onValueChange={(value) => setFilter(value as Filter)}
            />
          }
        >
          <Radio.Root value="all" nativeButton render={<SegmentedControlItem />}>
            All
            <span className="tabular-nums text-muted-foreground">
              {findings.length}
            </span>
          </Radio.Root>
          {present.map(({ severity, count }) => (
            <Radio.Root
              key={severity}
              value={severity}
              nativeButton
              render={<SegmentedControlItem />}
            >
              <span
                aria-hidden="true"
                className={cn("size-2 rounded-full", severityColor[severity])}
              />
              <span className="capitalize">{severity}</span>
              <span className="tabular-nums text-muted-foreground">{count}</span>
            </Radio.Root>
          ))}
        </SegmentedControl>
      )}
      {groupFindings(findings).map(({ path, findings: list }, index) => {
        const shown =
          filter === "all" ? list : list.filter((f) => f.severity === filter);
        return shown.length === 0 ? null : (
          <FileFindings
            key={path}
            id={fileAnchor(index)}
            path={path}
            patch={patches.get(path) ?? null}
            findings={shown.toSorted(
              (a, b) => a.line - b.line || severityRank(a) - severityRank(b),
            )}
            themeType={themeType}
          />
        );
      })}
    </div>
  );
}

function FileFindings({
  id,
  path,
  patch,
  findings,
  themeType,
}: {
  id: string;
  path: string;
  patch: string | null;
  findings: Finding[];
  themeType: ThemeType;
}) {
  const { full, annotations, rest } = useMemo(() => {
    const full = patch === null ? null : filePatch(path, patch);
    // A finding outside the patch would not render in the diff, so it goes
    // into the list below the diff instead.
    const inDiff = (f: Finding) =>
      full !== null && patch !== null && newSideLines(patch, f.line, f.line) !== null;
    return {
      full,
      annotations: findings.filter(inDiff).map(
        (f): DiffLineAnnotation<Finding> => ({
          side: "additions",
          lineNumber: f.line,
          metadata: f,
        }),
      ),
      rest: findings.filter((f) => !inDiff(f)),
    };
  }, [path, patch, findings]);
  const options = useMemo<FileDiffOptions<Finding, undefined>>(
    () => ({
      ...diffOptions(themeType),
      stickyHeader: true,
      // Keeps the sticky path below the mobile top bar.
      unsafeCSS:
        "@media (max-width: 47.99rem) { [data-diffs-header][data-sticky] { top: 3.5rem } }",
    }),
    [themeType],
  );

  return (
    <section id={id} aria-label={path} className="scroll-mt-20 pb-4 md:scroll-mt-4">
      {full !== null && annotations.length > 0 ? (
        <PatchDiff
          patch={full}
          options={options}
          style={diffBackground}
          lineAnnotations={annotations}
          renderAnnotation={(annotation) => (
            <FindingNote
              finding={annotation.metadata}
              original={
                patch === null
                  ? null
                  : newSideLines(
                      patch,
                      annotation.metadata.start_line ?? annotation.metadata.line,
                      annotation.metadata.line,
                    )
              }
              themeType={themeType}
            />
          )}
        />
      ) : (
        <p className="border-b bg-muted/40 px-4 py-2 font-mono text-xs break-all">
          {path}
        </p>
      )}
      {rest.length > 0 && (
        <ol className="divide-y">
          {rest.map((finding) => (
            <li key={finding.id}>
              <FindingNote finding={finding} original={null} themeType={themeType} showLine />
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}

function FindingNote({
  finding,
  original,
  themeType,
  showLine = false,
}: {
  finding: Finding;
  original: string[] | null;
  themeType: ThemeType;
  showLine?: boolean;
}) {
  const range =
    finding.start_line !== null && finding.start_line !== finding.line
      ? `${finding.start_line}–${finding.line}`
      : String(finding.line);
  return (
    <article
      className={cn(
        "space-y-2 border-s-3 bg-background px-4 py-3 font-sans",
        severityEdge[finding.severity],
      )}
    >
      <div className="flex flex-wrap items-center gap-2">
        <StatusBadge value={finding.severity} />
        <Badge variant="outline" className="capitalize">
          {finding.category}
        </Badge>
        {showLine && (
          <span className="font-mono text-xs text-muted-foreground">
            Line {range}
          </span>
        )}
        <span className="ms-auto text-xs text-muted-foreground">
          {finding.published ? "Posted on GitHub" : "Not posted"}
        </span>
      </div>
      <h3 className="text-sm font-semibold text-pretty break-words">
        {finding.title}
      </h3>
      <ReviewReport text={finding.body} />
      {finding.suggestion !== null && (
        <Suggestion
          path={finding.path}
          original={original}
          suggestion={finding.suggestion}
          themeType={themeType}
        />
      )}
    </article>
  );
}

/** The suggested change as a diff against the lines it replaces. */
export function Suggestion({
  path,
  original,
  suggestion,
  themeType,
}: {
  path: string;
  original: string[] | null;
  suggestion: string;
  themeType: ThemeType;
}) {
  const oldFile = useMemo(
    () => ({ name: path, contents: original === null ? "" : `${original.join("\n")}\n` }),
    [path, original],
  );
  const newFile = useMemo(
    () => ({ name: path, contents: `${suggestion.replace(/\n$/, "")}\n` }),
    [path, suggestion],
  );
  const options = useMemo<FileDiffOptions<undefined, undefined>>(
    () => ({
      ...diffOptions(themeType),
      disableFileHeader: true,
      disableLineNumbers: true,
    }),
    [themeType],
  );
  return (
    <figure className="overflow-hidden rounded-lg border">
      <figcaption className="border-b bg-muted/40 px-3 py-1.5 text-xs font-medium text-muted-foreground">
        Suggested change
      </figcaption>
      <MultiFileDiff
        oldFile={oldFile}
        newFile={newFile}
        options={options}
        style={diffBackground}
      />
    </figure>
  );
}
