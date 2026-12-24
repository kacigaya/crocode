"use client";

import { useState, type ReactNode } from "react";
import { Button } from "@/components/ui/button";

type View = { title: string; description: string; content: ReactNode };

/** Pull requests that need attention, with a switch to every open one. */
export function PullsSection({
  attention,
  open,
  openCount,
}: {
  attention: View;
  open: View;
  openCount: string;
}) {
  const [all, setAll] = useState(false);
  const view = all ? open : attention;
  return (
    <section aria-labelledby="work-title" className="space-y-2">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
        <h2 id="work-title" className="text-lg font-semibold">
          {view.title}
        </h2>
        {openCount !== "0" && (
          <Button variant="ghost" size="sm" onClick={() => setAll(!all)}>
            {all ? "Show only what needs attention" : `Show all ${openCount} open`}
          </Button>
        )}
      </div>
      <p className="text-pretty text-sm text-muted-foreground">
        {view.description}
      </p>
      <div hidden={all}>{attention.content}</div>
      <div hidden={!all}>{open.content}</div>
    </section>
  );
}
