import { useMemo, useState } from "react";
import { useConfig, useUpdateSettings } from "@/api/queries";
import type { components } from "@/api/schema";
import { ErrorBanner } from "@/components/ErrorBanner";
import { SaveBar } from "@/components/SaveBar";
import { UnsavedGuard } from "@/components/UnsavedGuard";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Input } from "@/components/ui/input";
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

function portError(port: string) {
  const n = Number(port);
  return port.trim() !== "" && Number.isInteger(n) && n >= 1 && n <= 65535
    ? undefined
    : "Port must be a whole number between 1 and 65535";
}

export function SettingsScreen() {
  const config = useConfig();
  const update = useUpdateSettings();
  const [local, setLocal] = useState<Draft | null>(null);
  const [showErrors, setShowErrors] = useState(false);
  const [restartPort, setRestartPort] = useState<number | null>(null);

  const server = useMemo(
    () => (config.data ? toDraft(config.data) : null),
    [config.data],
  );
  const draft = local ?? server;
  const dirty =
    draft !== null &&
    server !== null &&
    JSON.stringify(draft) !== JSON.stringify(server);

  const edit = (patch: Partial<Draft>) => {
    if (!draft) return;
    update.reset();
    setLocal({ ...draft, ...patch });
  };

  const save = () => {
    if (!draft || !server) return;
    setShowErrors(true);
    if (portError(draft.port)) return;
    const portChanged = draft.port.trim() !== server.port;
    update.mutate(toPayload(draft), {
      onSuccess: () => {
        setLocal(null);
        setShowErrors(false);
        setRestartPort(portChanged ? Number(draft.port) : null);
      },
    });
  };

  const error = draft && showErrors ? portError(draft.port) : undefined;

  return (
    <div className="space-y-6">
      <UnsavedGuard dirty={dirty} />
      <header className="flex items-center justify-between gap-4">
        <h1 className="font-semibold text-2xl">Settings</h1>
        <SaveBar
          dirty={dirty}
          pending={update.isPending}
          onSave={save}
          onDiscard={() => {
            update.reset();
            setLocal(null);
            setShowErrors(false);
          }}
        />
      </header>

      {config.error && (
        <ErrorBanner error={config.error} onRetry={() => config.refetch()} />
      )}
      {update.isError && <ErrorBanner error={update.error} title="Not saved" />}
      {restartPort !== null && !dirty && (
        <Alert>
          <AlertTitle>Restart required</AlertTitle>
          <AlertDescription>
            The proxy keeps listening on its current port until it is restarted.
            After a restart it will listen on {restartPort}.
          </AlertDescription>
        </Alert>
      )}
      {config.isPending && !config.error && (
        <p className="text-muted-foreground text-sm">Loading…</p>
      )}

      {draft && (
        <div className="grid max-w-xl gap-4">
          <Field label="Port" error={error}>
            {(id, describedBy) => (
              <Input
                id={id}
                aria-describedby={describedBy}
                type="number"
                value={draft.port}
                onChange={(e) => edit({ port: e.target.value })}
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
                onChange={(e) => edit({ proxyDb: e.target.value })}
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
                onChange={(e) => edit({ pricingDb: e.target.value })}
              />
            )}
          </Field>
        </div>
      )}
    </div>
  );
}
