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
import { Textarea } from "@/components/ui/textarea";
import { useSectionDraft } from "@/components/useSectionDraft";
import { Field, SwitchField } from "./accounts/fields";

type Draft = {
  port: string;
  proxyDb: string;
  pricingDb: string;
  affinityEnabled: boolean;
  /** One header per line. */
  affinityHeaders: string;
  retries: string;
  /** Seconds; empty means no limit. */
  timeout: string;
};

const toDraft = (c: components["schemas"]["ConfigPayload"]): Draft => ({
  port: String(c.port),
  proxyDb: c.proxy_db ?? "",
  pricingDb: c.pricing_db ?? "",
  affinityEnabled: c.affinity?.enabled ?? false,
  affinityHeaders: (c.affinity?.headers ?? []).join("\n"),
  retries: String(c.router?.num_retries ?? 0),
  timeout:
    c.router?.request_timeout_secs == null
      ? ""
      : String(c.router.request_timeout_secs),
});

export const MAX_RETRIES = 5;
export const MAX_TIMEOUT_SECS = 3600;

function retriesError(value: string) {
  const v = value.trim();
  return v === "" || (/^\d+$/.test(v) && Number(v) <= MAX_RETRIES)
    ? undefined
    : `Retries must be a whole number from 0 to ${MAX_RETRIES}`;
}

function timeoutError(value: string) {
  const v = value.trim();
  const n = Number(v);
  return v === "" || (/^\d+$/.test(v) && n >= 1 && n <= MAX_TIMEOUT_SECS)
    ? undefined
    : `Timeout must be 1 to ${MAX_TIMEOUT_SECS} seconds`;
}

/** An empty path is left out, which tells the daemon to keep its current value. */
const toPayload = (d: Draft): components["schemas"]["SettingsPayload"] => ({
  port: Number(d.port),
  proxy_db: d.proxyDb.trim() || undefined,
  pricing_db: d.pricingDb.trim() || undefined,
  affinity: {
    enabled: d.affinityEnabled,
    headers: d.affinityHeaders
      .split("\n")
      .map((h) => h.trim())
      .filter(Boolean),
  },
  router: {
    num_retries: Number(d.retries.trim() || 0),
    request_timeout_secs:
      d.timeout.trim() === "" ? null : Number(d.timeout.trim()),
  },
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
    if (!draft || !server) return;
    // Port and database paths are fixed by the Docker setup: send the server's
    // values and take only affinity and router from the draft.
    const sent: Draft = managed
      ? {
          ...draft,
          port: server.port,
          proxyDb: server.proxyDb,
          pricingDb: server.pricingDb,
        }
      : draft;
    revealErrors();
    if (
      portError(sent.port) ||
      retriesError(sent.retries) ||
      timeoutError(sent.timeout)
    ) {
      return;
    }
    const next = managed ? null : pendingRestart(server, sent);
    if (managed) edit(sent);
    update.mutate(toPayload(sent), {
      onSuccess: () => {
        saved(sent);
        setRestart(next);
        notifySaved("Settings");
      },
      onError: (e) => notifySaveFailed("Settings", e),
    });
  };

  const error = draft && showErrors ? portError(draft.port) : undefined;
  const retriesMessage =
    draft && showErrors ? retriesError(draft.retries) : undefined;
  const timeoutMessage =
    draft && showErrors ? timeoutError(draft.timeout) : undefined;

  return (
    <>
      <UnsavedGuard dirty={dirty} />
      <PageHeader
        title="Settings"
        description="Where the proxy listens, which database files it uses, and how it retries upstream calls and keeps conversations on one credential. Port and database changes need a restart."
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

      {draft && (
        <SectionCard
          title="Session affinity"
          description="Keep a conversation on the same account when a model has several credentials."
        >
          <div className="grid max-w-xl gap-4">
            <SwitchField
              label="Sticky sessions"
              hint="Requests with the same header values go to the same credential."
              checked={draft.affinityEnabled}
              onChange={(affinityEnabled) => change({ affinityEnabled })}
            />
            <Field label="Affinity headers" hint="One header name per line.">
              {(id, describedBy) => (
                <Textarea
                  id={id}
                  aria-describedby={describedBy}
                  className="font-mono"
                  rows={3}
                  value={draft.affinityHeaders}
                  onChange={(e) => change({ affinityHeaders: e.target.value })}
                />
              )}
            </Field>
          </div>
        </SectionCard>
      )}

      {draft && (
        <SectionCard
          title="Retries and timeout"
          description="Apply to every model."
        >
          <div className="grid max-w-xl grid-cols-1 gap-4 sm:grid-cols-2">
            <Field
              label="Retries"
              error={retriesMessage}
              hint="Extra attempts after a 429, 5xx, 529, network error or timeout."
            >
              {(id, describedBy) => (
                <Input
                  id={id}
                  aria-describedby={describedBy}
                  inputMode="numeric"
                  value={draft.retries}
                  onChange={(e) => change({ retries: e.target.value })}
                />
              )}
            </Field>
            <Field
              label="Request timeout (seconds)"
              error={timeoutMessage}
              hint="Per attempt, until the upstream starts answering. Empty means no limit."
            >
              {(id, describedBy) => (
                <Input
                  id={id}
                  aria-describedby={describedBy}
                  inputMode="numeric"
                  value={draft.timeout}
                  onChange={(e) => change({ timeout: e.target.value })}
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
