"use client";

import { RefreshCw } from "lucide-react";
import { useFormStatus } from "react-dom";
import { requestReview } from "@/app/(dashboard)/installations/[id]/actions";
import { Button } from "@/components/ui/button";

export function RequestReviewButton({
  installationId,
  repo,
  number,
  returnTo = "installation",
}: {
  installationId: number;
  repo: string;
  number: number;
  returnTo?: "installation" | "pull";
}) {
  return (
    <form
      action={requestReview.bind(
        null,
        String(installationId),
        repo,
        number,
        returnTo,
      )}
    >
      <Submit label={`Request review of ${repo}#${number}`} />
    </form>
  );
}

function Submit({ label }: { label: string }) {
  const { pending } = useFormStatus();
  return (
    <Button
      type="submit"
      variant="outline"
      size="sm"
      disabled={pending}
      loading={pending}
      aria-label={label}
    >
      <RefreshCw aria-hidden="true" />
      Request review
    </Button>
  );
}
