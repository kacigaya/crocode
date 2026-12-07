import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import type { AppAccess } from "@/lib/types";

export function AppAccessNotice({
  access,
  installationUrl,
}: {
  access: AppAccess;
  installationUrl: string;
}) {
  if (access.installation_missing.length === 0) return null;
  const link = "rounded-sm font-medium text-foreground underline";
  return (
    <Alert variant="warning">
      <AlertTitle>GitHub App access is out of date</AlertTitle>
      <AlertDescription>
        <p>
          Some CroCode features need more access. Missing:{" "}
          {access.installation_missing.map((item, index) => (
            <span key={item}>
              {index > 0 && ", "}
              <code>{item}</code>
            </span>
          ))}
          .
        </p>
        <ol className="list-decimal space-y-1 ps-5">
          {access.app_missing.length > 0 && (
            <li>
              In the{" "}
              <a className={link} href={access.app_settings_url}>
                GitHub App settings
              </a>
              , open Permissions &amp; events. Add the missing items and save.
            </li>
          )}
          <li>
            On the{" "}
            <a className={link} href={installationUrl}>
              installation page
            </a>
            , approve the new permissions.
          </li>
        </ol>
        <p>Only the App owner can change its settings.</p>
      </AlertDescription>
    </Alert>
  );
}
