import { ChevronRight } from "lucide-react";
import type { ReactNode } from "react";

/** Native details element for secondary content. */
export function Disclosure({
  summary,
  children,
}: {
  summary: ReactNode;
  children: ReactNode;
}) {
  return (
    <details>
      <summary className="flex w-fit cursor-pointer list-none flex-wrap items-center gap-x-2 gap-y-1 rounded-sm py-1 text-sm [&::-webkit-details-marker]:hidden">
        <ChevronRight
          aria-hidden="true"
          className="size-4 shrink-0 text-muted-foreground [[open]>summary>&]:rotate-90"
        />
        {summary}
      </summary>
      <div className="pt-2">{children}</div>
    </details>
  );
}
