import Link from "next/link";
import { Avatar } from "@/components/brand";
import { RequestReviewButton } from "@/components/request-review-button";
import { StatusBadge } from "@/components/status-badge";
import { TimeAgo } from "@/components/time-ago";
import { Badge } from "@/components/ui/badge";
import {
  Table,
  TableBody,
  TableHead,
  TableHeader,
  TableRow,
  TableCell,
} from "@/components/ui/table";
import { accountAvatar } from "@/lib/avatar";
import { pullPath } from "@/lib/pull";
import type { OpenPull } from "@/lib/types";

/** Open pull requests with the state of their newest CroCode review. */
export function OpenPullsTable({
  pulls,
  installationId,
  canRequest,
}: {
  pulls: OpenPull[];
  installationId: number;
  canRequest: boolean;
}) {
  return (
    <Table aria-label="Open pull requests">
      <TableHeader>
        <TableRow>
          <TableHead>Pull request</TableHead>
          <TableHead>CroCode review</TableHead>
          <TableHead className="hidden sm:table-cell">Updated</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {pulls.map((pull) => (
          <TableRow key={`${pull.repo_full_name}#${pull.number}`}>
            <TableCell className="w-full max-w-0 whitespace-normal py-3 sm:w-auto sm:max-w-md">
              <Link
                href={pullPath(
                  installationId,
                  pull.repo_full_name,
                  pull.number,
                )}
                className="line-clamp-2 w-fit break-words rounded-sm font-medium leading-5 hover:underline sm:line-clamp-1"
              >
                {pull.title}
              </Link>
              <div className="mt-1 flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
                {pull.author && (
                  <span className="contents" title={pull.author}>
                    <Avatar
                      name={pull.author}
                      image={pull.author_id ? accountAvatar(pull.author_id) : null}
                    />
                  </span>
                )}
                <span className="truncate font-mono">
                  {pull.repo_full_name}#{pull.number}
                  {pull.author && ` · ${pull.author}`}
                </span>
                {pull.draft && <Badge variant="outline">Draft</Badge>}
              </div>
            </TableCell>
            <TableCell className="py-3">
              <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
                {pull.review ? (
                  <Link
                    href={`/reviews/${pull.review.id}`}
                    className="inline-flex items-center gap-2 rounded-sm hover:underline"
                  >
                    <StatusBadge value={pull.review.status} />
                    <span className="text-xs tabular-nums text-muted-foreground">
                      {pull.review.finding_count}{" "}
                      {pull.review.finding_count === 1 ? "finding" : "findings"}
                    </span>
                    <span className="sr-only">, open review</span>
                  </Link>
                ) : (
                  <span className="text-xs text-muted-foreground">
                    Not reviewed
                  </span>
                )}
                {canRequest && (
                  <RequestReviewButton
                    installationId={installationId}
                    repo={pull.repo_full_name}
                    number={pull.number}
                  />
                )}
              </div>
            </TableCell>
            <TableCell className="hidden py-3 text-xs text-muted-foreground sm:table-cell">
              <TimeAgo value={pull.updated_at} />
            </TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  );
}
