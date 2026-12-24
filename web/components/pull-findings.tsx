"use client";

import { PatchDiff } from "@pierre/diffs/react";
import { ChevronRight, ExternalLink } from "lucide-react";
import { CopyButton } from "@/components/copy-button";
import {
  diffBackground,
  diffOptions,
  Suggestion,
  type ThemeType,
} from "@/components/review-findings";
import { ReviewReport } from "@/components/review-report";
import { StatusBadge } from "@/components/status-badge";
import { useIsDark } from "@/components/theme-toggle";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { filePatch, newSideLines, patchExcerpt } from "@/lib/patch";
import type { Finding, ReviewFile } from "@/lib/types";

export function PullFindings({
  findings,
  files,
  blobUrl,
  showHistory,
}: {
  findings: Finding[];
  files: ReviewFile[];
  blobUrl: string;
  showHistory: boolean;
}) {
  const dark = useIsDark();
  const themeType: ThemeType =
    dark === null ? "system" : dark ? "dark" : "light";
  const patches = new Map(files.map((file) => [file.path, file.patch]));
  return (
    <ol aria-label="Findings" className="divide-y border-y">
      {findings.map((finding, index) => (
        <li key={finding.id}>
          <PullFinding
            finding={finding}
            patch={patches.get(finding.path) ?? null}
            blobUrl={blobUrl}
            showHistory={showHistory}
            open={index === 0}
            themeType={themeType}
          />
        </li>
      ))}
    </ol>
  );
}

function PullFinding({
  finding,
  patch,
  blobUrl,
  showHistory,
  open,
  themeType,
}: {
  finding: Finding;
  patch: string | null;
  blobUrl: string;
  showHistory: boolean;
  open: boolean;
  themeType: ThemeType;
}) {
  const start = finding.start_line ?? finding.line;
  const range =
    start === finding.line ? `${start}` : `${start}–${finding.line}`;
  const excerpt = patch && patchExcerpt(patch, start, finding.line);
  const diff = excerpt && filePatch(finding.path, excerpt);
  const path = finding.path.split("/").map(encodeURIComponent).join("/");
  const anchor =
    start === finding.line ? `L${start}` : `L${start}-L${finding.line}`;
  return (
    <details open={open} className="group">
      <summary className="flex cursor-pointer list-none flex-wrap items-start gap-x-3 gap-y-1 rounded-sm py-3 [&::-webkit-details-marker]:hidden">
        <ChevronRight
          aria-hidden="true"
          className="mt-0.5 size-4 shrink-0 text-muted-foreground group-open:rotate-90"
        />
        <span className="w-16 shrink-0">
          <StatusBadge value={finding.severity} />
        </span>
        <span className="min-w-0 flex-1 basis-1/2">
          <span className="block text-pretty break-words text-sm font-semibold">
            {finding.title}
          </span>
          <span className="mt-0.5 block break-all font-mono text-xs text-muted-foreground">
            {finding.path}:{range}
          </span>
        </span>
        {showHistory && (
          <span className="text-xs tabular-nums text-muted-foreground max-sm:ms-26 max-sm:basis-full">
            {finding.review_count > 1
              ? `Reported in ${finding.review_count} reviews`
              : "New in this review"}
          </span>
        )}
      </summary>
      <div className="space-y-3 pb-5 sm:ps-26">
        <div className="flex flex-wrap items-center gap-2">
          <Badge variant="outline" className="capitalize">
            {finding.category}
          </Badge>
          <span className="text-xs text-muted-foreground">
            {finding.posted ? "Posted on GitHub" : "Not posted"}
          </span>
        </div>
        <ReviewReport text={finding.body} />
        {diff && (
          <PatchDiff
            patch={diff}
            options={{
              ...diffOptions(themeType),
              disableFileHeader: true,
              hunkSeparators: "simple",
            }}
            style={diffBackground}
          />
        )}
        {finding.suggestion !== null && (
          <Suggestion
            path={finding.path}
            original={
              patch === null ? null : newSideLines(patch, start, finding.line)
            }
            suggestion={finding.suggestion}
            themeType={themeType}
          />
        )}
        <div className="flex flex-wrap items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            render={<a href={`${blobUrl}/${path}#${anchor}`} />}
          >
            View on GitHub
            <span className="sr-only">
              , {finding.path} line {range}
            </span>
            <ExternalLink aria-hidden="true" />
          </Button>
          {finding.suggestion !== null && (
            <CopyButton value={finding.suggestion} label="suggested change" />
          )}
        </div>
      </div>
    </details>
  );
}
