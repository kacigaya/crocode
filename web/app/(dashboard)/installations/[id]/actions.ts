"use server";

import { revalidatePath } from "next/cache";
import { notFound, redirect } from "next/navigation";
import { api } from "@/lib/api";
import { ApiError } from "@/lib/api-client";
import { validInstallationId } from "@/lib/format";
import { pullPath, validRepo } from "@/lib/pull";
import { DEFAULT_AGENT, type Agents, type Installation } from "@/lib/types";

export async function saveSettings(id: string, form: FormData): Promise<never> {
  if (!validInstallationId(id)) notFound();
  const target = `/installations/${id}/settings`;
  function failure(code: string): never {
    redirect(`${target}?error=${code}`);
  }
  try {
    const installation = await api<Installation>(`/api/v1/installations/${id}`);
    if (!installation.can_admin) failure("forbidden");
    const agents = await api<Agents>("/api/v1/agents");
    const agent = form.get("agent");
    const model = form.get("model");
    if (
      typeof agent !== "string" ||
      (agent !== DEFAULT_AGENT && !agents.agents.includes(agent))
    )
      failure("agent");
    if (typeof model !== "string") failure("model");
    // Undefined keeps the stored URL: the API never returns it to the form.
    const url = form.get("digest_webhook_url");
    const newUrl = typeof url === "string" ? url.trim() : "";
    let digest: string | null | undefined;
    if (form.get("digest") !== "on")
      digest = installation.digest.enabled ? null : undefined;
    else if (newUrl) digest = newUrl;
    else if (!installation.digest.enabled) failure("digest_url");
    await api<Installation>(`/api/v1/installations/${id}/settings`, {
      method: "PATCH",
      body: {
        enabled: form.get("enabled") === "on",
        agent: agent === DEFAULT_AGENT ? null : agent,
        model: model.trim() || null,
        ...(digest === undefined ? {} : { digest_webhook_url: digest }),
      },
    });
    revalidatePath(target);
    redirect(`${target}?saved=1`);
  } catch (error) {
    if (error instanceof ApiError)
      failure(
        error.status === 403
          ? "forbidden"
          : error.status === 422
            ? "validation"
            : "api",
      );
    throw error;
  }
}

export async function requestReview(
  id: string,
  repo: string,
  number: number,
  returnTo: "installation" | "pull",
): Promise<never> {
  if (
    !validInstallationId(id) ||
    !validRepo(repo) ||
    !Number.isSafeInteger(number) ||
    number < 1
  )
    notFound();
  const target =
    returnTo === "pull"
      ? pullPath(id, repo, number)
      : `/installations/${id}`;
  let status: string;
  try {
    ({ status } = await api<{ status: string }>(
      `/api/v1/installations/${id}/review-requests`,
      { method: "POST", body: { repo, number }, throwNotFound: true },
    ));
  } catch (error) {
    if (error instanceof ApiError)
      redirect(
        `${target}?request_error=${error.status === 403 ? "forbidden" : error.status === 404 ? "missing" : error.status === 409 ? "conflict" : "api"}`,
      );
    throw error;
  }
  revalidatePath(target);
  redirect(`${target}?requested=${status === "active" ? "active" : "queued"}`);
}
