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
  affinityEnabled: boolean;
  /** One header per line. */
  affinityHeaders: string;
  retries: string;
  /** Seconds; empty means no limit. */
  timeout: string;
};

const toDraft = (c: components["schemas"]["ConfigPayload"]): Draft => ({
  port: String(c.port),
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

const toPayload = (d: Draft): components["schemas"]["SettingsPayload"] => ({
  port: Number(d.port),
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

/** The port the daemon listens on after a restart, when this save changed it. */
type Restart = { port: number };

function pendingRestart(server: Draft, draft: Draft): Restart | null {
  return draft.port.trim() !== server.port
    ? { port: Number(draft.port) }
    : null;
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
    // The port is fixed by the Docker setup: send the server's value and take
    // only affinity and router from the draft.
    const sent: Draft = managed ? { ...draft, port: server.port } : draft;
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
        description="Where the proxy listens, how it retries upstream calls, and how it keeps conversations on one credential. A port change needs a restart."
      />

      {config.error && (
        <ErrorBanner error={config.error} onRetry={() => config.refetch()} />
      )}
      {update.isError && <ErrorBanner error={update.error} title="Not saved" />}
      {restart && !dirty && (
        <Alert>
          <AlertTitle>Restart required</AlertTitle>
          <AlertDescription>
            <p>
              The proxy keeps listening on its current port until it is
              restarted. After a restart it will listen on {restart.port}.
            </p>
          </AlertDescription>
        </Alert>
      )}
      {config.isPending && !config.error && <PageSkeleton rows={1} />}

      {draft && (
        <SectionCard
          title="Daemon"
          description={
            managed ? "The port is managed by the Docker setup." : undefined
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
