import type { PullDetail } from "@/lib/types";

const pullState: Record<PullDetail["state"] | "draft", string> = {
  open: "Open",
  draft: "Draft",
  merged: "Merged",
  closed: "Closed",
};

export function PullSummary({ pull }: { pull: PullDetail }) {
  return (
    <>
      {pullState[pull.state === "open" && pull.draft ? "draft" : pull.state]}
      {pull.author && `, by ${pull.author}`}.{" "}
      {pull.changed_files.toLocaleString("en")}{" "}
      {pull.changed_files === 1 ? "file" : "files"} in {pull.commits}{" "}
      {pull.commits === 1 ? "commit" : "commits"},{" "}
      <span className="font-mono text-xs tabular-nums">
        <span className="text-success-foreground">
          +{pull.additions.toLocaleString("en")}
        </span>{" "}
        <span className="text-destructive-foreground">
          −{pull.deletions.toLocaleString("en")}
        </span>
      </span>
      , from <span className="break-all font-mono text-xs">{pull.head_ref}</span>{" "}
      into <span className="break-all font-mono text-xs">{pull.base_ref}</span>
    </>
  );
}
