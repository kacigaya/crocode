import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { VulnerabilityAlerts } from "@/components/vulnerability-alerts";
import { VulnerabilityCoverage } from "@/components/vulnerability-coverage";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { optionalApi } from "@/lib/api";
import { validInstallationId } from "@/lib/format";
import type { VulnerabilityReport } from "@/lib/types";
import {
  parseVulnerabilityFilters,
  vulnerabilityPageHref,
} from "@/lib/vulnerabilities";

export const metadata: Metadata = {
  title: "Vulnerabilities",
  description: "Open dependency vulnerabilities reported by GitHub Dependabot.",
};

export default async function VulnerabilitiesPage({
  params,
  searchParams,
}: {
  params: Promise<{ id: string }>;
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const { id } = await params;
  const search = await searchParams;
  const { page: value } = search;
  const filters = parseVulnerabilityFilters(search);
  const view =
    search.view === "repositories" ? "repositories" : "priority";
  if (
    !validInstallationId(id) ||
    (value !== undefined &&
      (typeof value !== "string" || !/^[1-9]\d{0,6}$/.test(value)))
  )
    notFound();
  const page = Number(value ?? "1");
  if (page > 1_000_000) notFound();
  const report = await optionalApi<VulnerabilityReport>(
    `/api/v1/installations/${id}/vulnerabilities?page=${page}`,
  );
  const webUrl = (
    process.env.GITHUB_WEB_URL?.trim() || "https://github.com"
  ).replace(/\/$/, "");
  if (report === null)
    return (
      <Alert variant="warning">
        <AlertTitle>Cannot load vulnerabilities</AlertTitle>
        <AlertDescription>
          GitHub did not return the repository list. Reload this page to try
          again.
        </AlertDescription>
      </Alert>
    );
  return (
    <VulnerabilityAlerts
      key={vulnerabilityPageHref(page, filters, view)}
      report={report}
      webUrl={webUrl}
      page={page}
      initialFilters={filters}
      initialView={view}
      coverage={<VulnerabilityCoverage report={report} webUrl={webUrl} />}
    />
  );
}
