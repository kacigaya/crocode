"use client";

import { useState, type ReactNode } from "react";
import { useFormStatus } from "react-dom";
import { saveSettings } from "@/app/(dashboard)/installations/[id]/actions";
import {
  Autocomplete,
  AutocompleteEmpty,
  AutocompleteInput,
  AutocompleteItem,
  AutocompleteList,
  AutocompletePopup,
} from "@/components/ui/autocomplete";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { formatTime } from "@/lib/format";
import { DEFAULT_AGENT, type Agents, type Installation } from "@/lib/types";
import { cn } from "@/lib/utils";

type ModelItem = { value: string; label: string; name: string };

export function SettingsForm({
  installation,
  agents,
  error,
  saved: justSaved,
}: {
  installation: Installation;
  agents: Agents;
  error?: string;
  saved: boolean;
}) {
  const action = saveSettings.bind(null, String(installation.id));
  const disabled = !installation.can_admin;
  // "default" stores null, so the installation follows the server default.
  const items = [
    { value: DEFAULT_AGENT, label: `Server default (${agents.default})` },
    ...agents.agents.map((value) => ({ label: value, value })),
  ];
  const saved = installation.settings.agent ?? DEFAULT_AGENT;
  const unavailable = saved !== DEFAULT_AGENT && !agents.agents.includes(saved);
  if (unavailable)
    items.push({ value: saved, label: `${saved} (unavailable)` });

  const [enabled, setEnabled] = useState(installation.settings.enabled);
  const [agent, setAgent] = useState(saved);
  const [model, setModel] = useState(installation.settings.model ?? "");
  const digest = installation.digest;
  const [digestOn, setDigestOn] = useState(digest.enabled || error === "digest_url");
  const [url, setUrl] = useState("");
  // Each server response brings a new object. After a save, drop the URL.
  const [loaded, setLoaded] = useState(installation);
  if (loaded !== installation) {
    setLoaded(installation);
    if (justSaved) setUrl("");
  }
  const dirty =
    enabled !== installation.settings.enabled ||
    agent !== saved ||
    model.trim() !== (installation.settings.model ?? "") ||
    digestOn !== digest.enabled ||
    (digestOn && url.trim() !== "");
  const effective = agent === DEFAULT_AGENT ? agents.default : agent;
  const models: ModelItem[] = (agents.models[effective] ?? []).map((m) => ({
    value: m.id,
    label: m.id,
    name: m.name,
  }));

  function changeAgent(next: string) {
    setAgent(next);
    const nextAgent = next === DEFAULT_AGENT ? agents.default : next;
    // A model name belongs to one agent CLI. Keep it only when the new agent lists it.
    if (!(agents.models[nextAgent] ?? []).some((m) => m.id === model.trim()))
      setModel("");
  }

  function discard() {
    setEnabled(installation.settings.enabled);
    setAgent(saved);
    setModel(installation.settings.model ?? "");
    setDigestOn(digest.enabled);
    setUrl("");
  }

  return (
    <form action={action} className="space-y-10">
      <fieldset disabled={disabled}>
        <legend className="text-lg font-semibold">Reviews</legend>
        <p className="mt-1 text-pretty text-sm text-muted-foreground">
          {disabled
            ? "Read only. An account owner or organization admin can change these settings."
            : "These settings apply to every repository in this installation."}
        </p>
        <Field
          id="enabled"
          label="Enable reviews"
          hint="Review new pull requests and each new push to them."
          toggle
        >
          <Switch
            id="enabled"
            aria-labelledby="enabled-label"
            name="enabled"
            value="on"
            checked={enabled}
            onCheckedChange={setEnabled}
            disabled={disabled}
            aria-describedby="enabled-hint"
          />
        </Field>
        <Field
          id="agent"
          label="Agent"
          hint="The agent CLI that reviews pull requests. The server default follows the CroCode server configuration."
        >
          <Select
            name="agent"
            items={items}
            value={agent}
            onValueChange={(value) => value !== null && changeAgent(value)}
            disabled={disabled}
            required
          >
            <SelectTrigger
              id="agent"
              aria-invalid={error === "agent" || undefined}
              aria-describedby={`agent-hint${error === "agent" ? " settings-error" : ""}`}
            >
              <SelectValue />
            </SelectTrigger>
            <SelectPopup>
              {items.map((item) => (
                <SelectItem
                  key={item.value}
                  value={item.value}
                  disabled={
                    item.value !== DEFAULT_AGENT &&
                    !agents.agents.includes(item.value)
                  }
                >
                  {item.label}
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
          {unavailable && agent === saved && (
            <p className="mt-2 text-sm text-warning-foreground">
              The saved agent is unavailable. Select an available agent before
              saving.
            </p>
          )}
        </Field>
        <Field
          id="model"
          label="Model"
          hint={
            models.length > 0
              ? `${models.length} ${models.length === 1 ? "model" : "models"} detected for ${effective}. You can also type another model name. Leave empty to use the agent default.`
              : `No models detected for ${effective} yet. The worker checks at start and every 6 hours. Type a model name, or leave empty to use the agent default.`
          }
        >
          <Autocomplete
            items={models}
            value={model}
            onValueChange={setModel}
            openOnInputClick
            disabled={disabled}
          >
            <AutocompleteInput
              id="model"
              name="model"
              placeholder={`${effective} default`}
              aria-invalid={error === "model" || undefined}
              aria-describedby={`model-hint${error === "model" ? " settings-error" : ""}`}
              autoComplete="off"
              spellCheck={false}
              className="font-mono"
              showTrigger={models.length > 0}
              showClear={model !== ""}
            />
            <AutocompletePopup>
              <AutocompleteEmpty>
                No detected model matches. CroCode uses the name you typed.
              </AutocompleteEmpty>
              <AutocompleteList>
                {(item: ModelItem) => (
                  <AutocompleteItem key={item.value} value={item}>
                    <span className="font-mono">{item.value}</span>
                    {item.name !== item.value && (
                      <span className="ms-auto ps-3 text-xs text-muted-foreground">
                        {item.name}
                      </span>
                    )}
                  </AutocompleteItem>
                )}
              </AutocompleteList>
            </AutocompletePopup>
          </Autocomplete>
        </Field>
      </fieldset>
      <fieldset disabled={disabled}>
        <legend className="text-lg font-semibold">Weekly security digest</legend>
        <p className="mt-1 text-pretty text-sm text-muted-foreground">
          Every 7 days, CroCode posts new Dependabot alerts, fixed alerts, and
          open alerts past their deadline to a chat webhook.
        </p>
        <Field
          id="digest"
          label="Send the digest"
          hint="The message leaves GitHub. It names repositories, packages, and advisories."
          toggle
          status={
            digest.enabled && (
              <p role="status" className="mt-1 break-words text-sm">
                Sends to{" "}
                <span className="font-mono text-xs">{digest.webhook_host}</span>
                .{" "}
                {digest.sent_at
                  ? `Last sent ${formatTime(digest.sent_at)}.`
                  : "Not sent yet. The first digest goes out within about 10 minutes."}
                {digest.error && (
                  <span className="mt-1 block text-destructive-foreground">
                    Last attempt failed: {digest.error}. CroCode tries again
                    every hour.
                  </span>
                )}
              </p>
            )
          }
        >
          <Switch
            id="digest"
            aria-labelledby="digest-label"
            name="digest"
            value="on"
            checked={digestOn}
            onCheckedChange={setDigestOn}
            disabled={disabled}
            aria-describedby="digest-hint"
          />
        </Field>
        {digestOn && (
          <Field
            id="digest-url"
            label={digest.enabled ? "New webhook URL" : "Webhook URL"}
            hint={`${digest.enabled ? "Leave empty to keep the current URL. " : ""}Use an HTTPS Slack or Mattermost incoming webhook, or a Discord webhook URL that ends in /slack. CroCode stores the URL encrypted and never shows it again.`}
          >
            <Input
              id="digest-url"
              name="digest_webhook_url"
              type="url"
              inputMode="url"
              autoComplete="off"
              spellCheck={false}
              required={!digest.enabled}
              placeholder="https://hooks.slack.com/services/…"
              value={url}
              onChange={(event) => setUrl(event.target.value)}
              aria-invalid={error === "digest_url" || undefined}
              aria-describedby={`digest-url-hint${error === "digest_url" ? " settings-error" : ""}`}
              className="font-mono"
            />
          </Field>
        )}
      </fieldset>
      <div
        className={cn(
          "flex min-h-14 flex-wrap items-center gap-3 bg-background py-3",
          dirty && "sticky bottom-0 z-10 border-t",
        )}
      >
        <SaveButton disabled={disabled || agents.agents.length === 0} />
        {dirty && (
          <Button variant="ghost" onClick={discard}>
            Discard
          </Button>
        )}
        <p role="status" className="text-sm text-muted-foreground">
          {agents.agents.length === 0
            ? "No agents are available on this server."
            : dirty
              ? "You have unsaved changes."
              : justSaved && "Settings saved."}
        </p>
      </div>
    </form>
  );
}

/** One setting: label and help on the left, control on the right. */
function Field({
  id,
  label,
  hint,
  status,
  toggle,
  children,
}: {
  id: string;
  label: string;
  hint: string;
  status?: ReactNode;
  /** Keeps a switch beside its label on small screens. */
  toggle?: boolean;
  children: ReactNode;
}) {
  return (
    <div
      className={cn(
        "grid items-start gap-x-10 gap-y-3 border-b py-5 last:border-b-0",
        toggle
          ? "grid-cols-[minmax(0,1fr)_auto]"
          : "sm:grid-cols-[minmax(0,1fr)_18rem]",
      )}
    >
      <div>
        <label
          id={`${id}-label`}
          htmlFor={id}
          className="text-sm font-medium"
        >
          {label}
        </label>
        {status}
        <p
          id={`${id}-hint`}
          className="mt-0.5 text-pretty text-xs text-muted-foreground"
        >
          {hint}
        </p>
      </div>
      <div className="min-w-0">{children}</div>
    </div>
  );
}

function SaveButton({ disabled }: { disabled: boolean }) {
  const { pending } = useFormStatus();
  return (
    <Button type="submit" disabled={disabled || pending} loading={pending}>
      Save settings
    </Button>
  );
}
