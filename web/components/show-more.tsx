"use client";

import { useState, type ReactNode } from "react";
import { Button } from "@/components/ui/button";

const LIMIT = 5;

/** Shows the first five rows of the table in `children` until expanded. */
export function ShowMore({
  total,
  children,
  after,
}: {
  total: number;
  children: ReactNode;
  after?: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const extra = total - LIMIT;
  return (
    <div className="space-y-2">
      <div
        data-open={open}
        className="-mx-2.5 data-[open=false]:[&_tbody>tr:nth-child(n+6)]:hidden"
      >
        {children}
      </div>
      {(extra > 0 || after) && (
        <div className="flex flex-wrap gap-2">
          {extra > 0 && (
            <Button
              variant="outline"
              size="sm"
              aria-expanded={open}
              onClick={() => setOpen(!open)}
            >
              {open ? "Show fewer" : `Show ${extra} more`}
            </Button>
          )}
          {after}
        </div>
      )}
    </div>
  );
}
