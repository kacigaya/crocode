import { Plus } from "lucide-react";
import type { Metadata } from "next";
import Link from "next/link";
import { Avatar } from "@/components/brand";
import { PageHeader } from "@/components/page-header";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { api } from "@/lib/api";
import { accountAvatar } from "@/lib/avatar";
import { getEnv } from "@/lib/env";
import type { Agents, Installation } from "@/lib/types";

export const metadata: Metadata = { title: "Installations" };

export default async function InstallationsPage() {
  const [installations, agents] = await Promise.all([
    api<Installation[]>("/api/v1/installations"),
    api<Agents>("/api/v1/agents"),
  ]);
  const installUrl = `https://github.com/apps/${getEnv().appSlug}/installations/new`;
  const rows = installations.toSorted(
    (a, b) => Number(b.suspended) - Number(a.suspended),
  );
  const install = (
    <Button render={<a href={installUrl} />}>
      <Plus aria-hidden="true" />
      Install GitHub App
    </Button>
  );
  return (
    <>
      <PageHeader
        title="Installations"
        description={`GitHub accounts that you can access on this server. They use ${agents.default} unless you choose another agent.`}
        actions={installations.length > 0 ? install : undefined}
      />
      {installations.length === 0 ? (
        <section className="rounded-xl border border-dashed px-6 py-14 text-center">
          <h2 className="text-lg font-semibold">No installations yet</h2>
          <p className="mx-auto mt-2 max-w-md text-pretty text-sm text-muted-foreground">
            Install the GitHub App on a personal account or organization. It
            appears here after this server receives the installation event.
          </p>
          <div className="mt-6">{install}</div>
        </section>
      ) : (
        <div className="-mx-2.5">
          <Table aria-label="Installations">
            <TableHeader>
              <TableRow>
                <TableHead>Account</TableHead>
                <TableHead className="hidden sm:table-cell">Agent</TableHead>
                <TableHead className="text-right">Reviews</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((installation) => (
                <TableRow key={installation.id}>
                  <TableCell className="w-full whitespace-normal py-3.5">
                    <div className="flex items-center gap-3">
                      <Avatar
                        name={installation.account_login}
                        image={accountAvatar(installation.account_id)}
                        size="lg"
                      />
                      <div className="min-w-0">
                        <Link
                          href={`/installations/${installation.id}`}
                          className="rounded-sm break-words font-medium leading-5 after:absolute after:inset-0"
                        >
                          {installation.account_login}
                        </Link>
                        <p className="mt-1 text-xs leading-4 text-muted-foreground">
                          {installation.account_type},{" "}
                          {installation.repository_selection === "all"
                            ? "all repositories"
                            : "selected repositories"}
                          {!installation.can_admin &&
                            ". You have read-only access."}
                        </p>
                      </div>
                    </div>
                  </TableCell>
                  <TableCell className="hidden pe-10 font-mono text-xs text-muted-foreground sm:table-cell">
                    {installation.settings.agent ?? agents.default}
                  </TableCell>
                  <TableCell className="text-right">
                    {installation.suspended ? (
                      <Badge variant="warning">Suspended</Badge>
                    ) : installation.settings.enabled ? (
                      "On"
                    ) : (
                      <span className="text-muted-foreground">Off</span>
                    )}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      )}
    </>
  );
}
