import { useMemo, useState } from "react";
import { useConfig, useStatus, useUpdateSettings } from "@/api/queries";
import type { components } from "@/api/schema";
import { ErrorBanner } from "@/components/ErrorBanner";
import { notifySaved, notifySaveFailed } from "@/components/notify";
import { PageHeader } from "@/components/PageHeader";
import { PageSkeleton } from "@/components/PageSkeleton";
import { SaveBar } from "@/components/SaveBar";
import { SectionCard } from "@/components/SectionCard";
import { UnsavedGuard } from "@/components/UnsavedGuard";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Input } from "@/components/ui/input";
import { useSectionDraft } from "@/components/useSectionDraft";
import { Field } from "./providers/fields";

type Draft = { port: string; proxyDb: string; pricingDb: string };

const toDraft = (c: components["schemas"]["ConfigPayload"]): Draft => ({
  port: String(c.port),
  proxyDb: c.proxy_db ?? "",
  pricingDb: c.pricing_db ?? "",
});

/** An empty path is left out, which tells the daemon to keep its current value. */
const toPayload = (d: Draft): components["schemas"]["SettingsPayload"] => ({
  port: Number(d.port),
  proxy_db: d.proxyDb.trim() || undefined,
  pricing_db: d.pricingDb.trim() || undefined,
});

/** Settings the daemon reads only at startup, as changed by this save. */
type Restart = { port: number | null; paths: string[] };

function pendingRestart(server: Draft, draft: Draft): Restart | null {
  const port = draft.port.trim() !== server.port ? Number(draft.port) : null;
  const pathChanged = (next: string, current: string) =>
    next.trim() !== "" && next.trim() !== current;
  const paths = [
    pathChanged(draft.proxyDb, server.proxyDb) && "proxy database path",
    pathChanged(draft.pricingDb, server.pricingDb) && "pricing database path",
  ].filter((p): p is string => Boolean(p));
  return port === null && paths.length === 0 ? null : { port, paths };
}

function portError(port: string) {
  const n = Number(port);
  return port.trim() !== "" && Number.isInteger(n) && n >= 1 && n <= 65535
    ? undefined
    : "Port must be a whole number between 1 and 65535";
}

export function SettingsScreen() {
  const config = useConfig();
  const status = useStatus();
  const update = useUpdateSettings();
  const [restart, setRestart] = useState<Restart | null>(null);
  const managed = status.data?.managed_by_container === true;

  const server = useMemo(
    () => (config.data ? toDraft(config.data) : null),
    [config.data],
  );
  const { draft, dirty, showErrors, edit, discard, revealErrors, saved } =
    useSectionDraft(server, (d) => JSON.stringify(d), update);

  const change = (patch: Partial<Draft>) =>
    draft && edit({ ...draft, ...patch });

  const save = () => {
    if (managed) return;
    if (!draft || !server) return;
    revealErrors();
    if (portError(draft.port)) return;
    const next = pendingRestart(server, draft);
    update.mutate(toPayload(draft), {
      onSuccess: () => {
        saved(draft);
        setRestart(next);
        notifySaved("Settings");
      },
      onError: (e) => notifySaveFailed("Settings", e),
    });
  };

  const error = draft && showErrors ? portError(draft.port) : undefined;

  return (
    <>
      <UnsavedGuard dirty={dirty} />
      <PageHeader
        title="Settings"
        description="Where the proxy listens and which database files it uses. Changes here need a restart."
      />

      {config.error && (
        <ErrorBanner error={config.error} onRetry={() => config.refetch()} />
      )}
      {update.isError && <ErrorBanner error={update.error} title="Not saved" />}
      {restart && !dirty && (
        <Alert>
          <AlertTitle>Restart required</AlertTitle>
          <AlertDescription>
            {restart.port !== null && (
              <p>
                The proxy keeps listening on its current port until it is
                restarted. After a restart it will listen on {restart.port}.
              </p>
            )}
            {restart.paths.length > 0 && (
              <p>
                The new {restart.paths.join(" and ")}{" "}
                {restart.paths.length > 1 ? "take" : "takes"} effect after the
                proxy is restarted. Until then it keeps using the current files.
              </p>
            )}
          </AlertDescription>
        </Alert>
      )}
      {config.isPending && !config.error && <PageSkeleton rows={1} />}

      {draft && (
        <SectionCard
          title="Daemon"
          description={
            managed
              ? "Port and database paths are managed by the Docker setup."
              : undefined
          }
        >
          <div className="grid max-w-xl gap-4">
            <Field label="Port" error={error}>
              {(id, describedBy) => (
                <Input
                  id={id}
                  aria-describedby={describedBy}
                  type="number"
                  value={draft.port}
                  disabled={managed}
                  onChange={(e) => change({ port: e.target.value })}
                />
              )}
            </Field>
            <Field
              label="Proxy database path"
              hint="Request log. Leave empty to keep the current path."
            >
              {(id, describedBy) => (
                <Input
                  id={id}
                  aria-describedby={describedBy}
                  value={draft.proxyDb}
                  disabled={managed}
                  onChange={(e) => change({ proxyDb: e.target.value })}
                />
              )}
            </Field>
            <Field
              label="Pricing database path"
              hint="Leave empty to keep the current path."
            >
              {(id, describedBy) => (
                <Input
                  id={id}
                  aria-describedby={describedBy}
                  value={draft.pricingDb}
                  disabled={managed}
                  onChange={(e) => change({ pricingDb: e.target.value })}
                />
              )}
            </Field>
          </div>
        </SectionCard>
      )}

      <SaveBar
        dirty={dirty}
        pending={update.isPending}
        onSave={save}
        onDiscard={discard}
      />
    </>
  );
}
