import { ExternalLink } from "lucide-react";
import { notFound } from "next/navigation";
import { AppAccessNotice } from "@/components/app-access-notice";
import { Avatar } from "@/components/brand";
import { PageHeader } from "@/components/page-header";
import { SectionNav } from "@/components/section-nav";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { api, optionalApi } from "@/lib/api";
import { accountAvatar } from "@/lib/avatar";
import { validInstallationId } from "@/lib/format";
import type { AppAccess, Installation } from "@/lib/types";

export default async function InstallationLayout({
  children,
  params,
}: {
  children: React.ReactNode;
  params: Promise<{ id: string }>;
}) {
  const { id } = await params;
  if (!validInstallationId(id)) notFound();
  const [installation, appAccess] = await Promise.all([
    api<Installation>(`/api/v1/installations/${id}`),
    optionalApi<AppAccess>(`/api/v1/installations/${id}/app-access`),
  ]);
  const githubUrl =
    installation.account_type === "Organization"
      ? `https://github.com/organizations/${encodeURIComponent(installation.account_login)}/settings/installations/${installation.id}`
      : `https://github.com/settings/installations/${installation.id}`;
  const base = `/installations/${installation.id}`;
  return (
    <>
      <PageHeader
        leading={
          <Avatar
            name={installation.account_login}
            image={accountAvatar(installation.account_id)}
            size="lg"
          />
        }
        title={installation.account_login}
        description={
          <>
            {installation.account_type},{" "}
            {installation.repository_selection === "all"
              ? "all repositories"
              : "selected repositories"}
            .
            {!installation.suspended &&
              (installation.settings.enabled
                ? " Reviews are on."
                : " Reviews are off.")}
          </>
        }
        badges={
          <>
            {installation.suspended && (
              <Badge variant="warning">Suspended on GitHub</Badge>
            )}
            {!installation.can_admin && (
              <Badge variant="outline">Read only</Badge>
            )}
          </>
        }
        actions={
          <Button variant="ghost" render={<a href={githubUrl} />}>
            Manage on GitHub
            <ExternalLink aria-hidden="true" />
          </Button>
        }
      />
      <SectionNav
        label="Installation"
        links={[
          { href: base, label: "Overview", prefetch: true },
          {
            href: `${base}/vulnerabilities`,
            label: "Vulnerabilities",
            prefetch: true,
          },
          { href: `${base}/settings`, label: "Settings" },
        ]}
      />
      {appAccess && (
        <AppAccessNotice access={appAccess} installationUrl={githubUrl} />
      )}
      {children}
    </>
  );
}
