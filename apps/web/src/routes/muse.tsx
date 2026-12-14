import { useEffect, useState } from "react";
import {
  useMuseBridge,
  useRotateMuseTokens,
  useUpdateMuseSettings,
} from "@/api/queries";
import type { components } from "@/api/schema";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CopyButton } from "@/components/CopyButton";
import { ErrorBanner } from "@/components/ErrorBanner";
import { notifySaved, notifySaveFailed } from "@/components/notify";
import { PageHeader } from "@/components/PageHeader";
import { PageSkeleton } from "@/components/PageSkeleton";
import { SecretField } from "@/components/SecretField";
import { SectionCard } from "@/components/SectionCard";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Field } from "./accounts/fields";

type Info = components["schemas"]["MuseBridgeInfo"];
type Job = components["schemas"]["MuseVideoJobDto"];

export const MIN_TIMEOUT_SECS = 60;
export const MAX_TIMEOUT_SECS = 7200;

const TAB_LABELS: Record<string, string> = {
  ready: "muse.ai tab ready",
  loading: "muse.ai tab loading",
  missing: "muse.ai tab not open yet (opens with the first video)",
  signed_out: "muse.ai is signed out — sign in to muse.ai in Chrome",
};

/** The Claude Desktop `mcpServers` entry for this proxy. */
export function claudeDesktopConfig(origin: string, token: string) {
  return JSON.stringify(
    {
      mcpServers: {
        muse: {
          command: "npx",
          args: [
            "-y",
            "mcp-remote",
            `${origin}/mcp`,
            "--header",
            `Authorization: Bearer ${token}`,
          ],
        },
      },
    },
    null,
    2,
  );
}

function timeoutError(value: string) {
  const v = value.trim();
  const n = Number(v);
  return /^\d+$/.test(v) && n >= MIN_TIMEOUT_SECS && n <= MAX_TIMEOUT_SECS
    ? undefined
    : `Timeout must be ${MIN_TIMEOUT_SECS} to ${MAX_TIMEOUT_SECS} seconds`;
}

function StatusSection({ info }: { info: Info }) {
  const s = info.status;
  return (
    <SectionCard title="Bridge">
      <div className="flex flex-wrap items-center gap-2">
        <Badge variant={s.connected ? "default" : "destructive"}>
          {s.connected ? "Connected" : "Not connected"}
        </Badge>
        {s.connected && s.tab && (
          <span className="text-sm">{TAB_LABELS[s.tab] ?? s.tab}</span>
        )}
        {s.busy && (
          <Badge variant="secondary">
            Rendering{s.queue_len > 0 ? `, ${s.queue_len} waiting` : ""}
          </Badge>
        )}
      </div>
      {!s.connected && (
        <p className="text-muted-foreground text-sm">
          Open Chrome with the cli-router Muse bridge extension installed and
          its bridge token set.
        </p>
      )}
      {s.extension_version && (
        <p className="text-muted-foreground text-xs">
          Extension {s.extension_version}
        </p>
      )}
      {s.last_error && (
        <p className="text-muted-foreground text-xs">
          Last error: {s.last_error}
        </p>
      )}
    </SectionCard>
  );
}

function ClaudeDesktopSection({ info }: { info: Info }) {
  const origin = window.location.origin;
  const masked = claudeDesktopConfig(origin, "<MCP token>");
  return (
    <SectionCard
      title="Claude Desktop"
      description="Add this to claude_desktop_config.json (Settings → Developer → Edit Config), then restart Claude Desktop. Needs Node.js for npx."
    >
      <div className="flex items-start gap-2">
        <figure
          aria-label="Claude Desktop config"
          className="m-0 min-w-0 flex-1"
        >
          <pre className="overflow-x-auto rounded-md bg-muted p-3 text-xs">
            {masked}
          </pre>
        </figure>
        <CopyButton
          value={claudeDesktopConfig(origin, info.mcp_token)}
          label="Copy Claude Desktop config"
        />
      </div>
      <Field label="MCP token" hint="Copied into the config above.">
        {() => <SecretField value={info.mcp_token} label="MCP token" />}
      </Field>
    </SectionCard>
  );
}

function ExtensionSection({ info }: { info: Info }) {
  const rotate = useRotateMuseTokens();
  const [confirming, setConfirming] = useState(false);
  return (
    <SectionCard
      title="Chrome extension"
      action={
        <Button
          variant="outline"
          size="sm"
          onClick={() => {
            rotate.reset();
            setConfirming(true);
          }}
        >
          Rotate tokens
        </Button>
      }
    >
      <ol className="list-decimal space-y-1 pl-5 text-sm">
        <li>
          In Chrome, open <code>chrome://extensions</code>, turn on Developer
          mode, choose <em>Load unpacked</em> and pick the{" "}
          <code>apps/muse-bridge-extension</code> folder of cli-router.
        </li>
        <li>
          In the extension's settings, set the proxy URL to{" "}
          <code>{window.location.origin}</code> and paste the bridge token.
        </li>
        <li>
          Sign in to muse.ai in that Chrome. The extension opens its own muse.ai
          window and leaves your other tabs alone.
        </li>
      </ol>
      <Field label="Bridge token">
        {() => <SecretField value={info.bridge_token} label="bridge token" />}
      </Field>
      <ConfirmDialog
        open={confirming}
        onOpenChange={setConfirming}
        title="Rotate both tokens?"
        description="The extension disconnects and Claude Desktop stops working until you paste the new bridge token into the extension and the new MCP config into Claude Desktop."
        confirmLabel="Rotate"
        destructive
        pending={rotate.isPending}
        error={rotate.error}
        onConfirm={() =>
          rotate.mutate(undefined, {
            onSuccess: () => {
              setConfirming(false);
              notifySaved("Tokens");
            },
          })
        }
      />
    </SectionCard>
  );
}

function TimeoutSection({ info }: { info: Info }) {
  const update = useUpdateMuseSettings();
  const [value, setValue] = useState(String(info.job_timeout_secs));
  const [showError, setShowError] = useState(false);
  useEffect(
    () => setValue(String(info.job_timeout_secs)),
    [info.job_timeout_secs],
  );
  const error = showError ? timeoutError(value) : undefined;
  const dirty = value.trim() !== String(info.job_timeout_secs);
  const save = () => {
    setShowError(true);
    if (timeoutError(value)) return;
    update.mutate(
      { job_timeout_secs: Number(value.trim()) },
      {
        onSuccess: () => {
          setShowError(false);
          notifySaved("Job timeout");
        },
        onError: (e) => notifySaveFailed("Job timeout", e),
      },
    );
  };
  return (
    <SectionCard
      title="Job timeout"
      description="How long one video may render before it is cancelled. While muse.ai still shows it working, it gets half as long again once."
    >
      <div className="flex items-end gap-2">
        <div className="w-48">
          <Field label="Timeout (seconds)" error={error}>
            {(id, describedBy) => (
              <Input
                id={id}
                inputMode="numeric"
                value={value}
                aria-describedby={describedBy}
                aria-invalid={error ? true : undefined}
                onChange={(e) => setValue(e.target.value)}
              />
            )}
          </Field>
        </div>
        <Button
          onClick={save}
          disabled={!dirty || update.isPending}
          className={error ? "mb-5" : undefined}
        >
          Save
        </Button>
      </div>
      {update.error != null && (
        <ErrorBanner error={update.error} title="Not saved" />
      )}
    </SectionCard>
  );
}

const STATE_LABELS: Record<string, string> = {
  queued: "Queued",
  running: "Rendering",
  done: "Done",
  failed: "Failed",
};

function JobRow({ job }: { job: Job }) {
  return (
    <li className="space-y-1 border-b py-2 last:border-b-0">
      <div className="flex flex-wrap items-center gap-2">
        <Badge
          variant={
            job.state === "failed"
              ? "destructive"
              : job.state === "done"
                ? "default"
                : "secondary"
          }
        >
          {STATE_LABELS[job.state] ?? job.state}
        </Badge>
        <span className="text-muted-foreground text-xs">
          {new Date(job.created_at_ms).toLocaleString()}
        </span>
        {job.file_name && (
          <a
            className="text-primary text-sm underline-offset-4 hover:underline"
            href={`/muse-videos/${job.file_name}`}
            target="_blank"
            rel="noreferrer"
          >
            {job.file_name}
          </a>
        )}
      </div>
      <p className="text-sm">{job.prompt}</p>
      {job.state === "failed" && (
        <p className="text-destructive text-xs">
          {job.error_code}: {job.error}
        </p>
      )}
      {(job.state === "running" || job.state === "queued") && job.progress && (
        <p className="text-muted-foreground text-xs">{job.progress}</p>
      )}
    </li>
  );
}

function RecentSection({ info }: { info: Info }) {
  return (
    <SectionCard
      title="Recent videos"
      description={
        <>
          Saved in <code>{info.videos_dir}</code>. Put first-frame images in{" "}
          <code>{info.inputs_dir}</code>. The list is kept in memory and clears
          when the proxy restarts; the files stay.
        </>
      }
    >
      {info.recent.length === 0 ? (
        <p className="text-muted-foreground text-sm">
          No videos since the proxy started.
        </p>
      ) : (
        <ul aria-label="Recent videos">
          {info.recent.map((job) => (
            <JobRow key={job.job_id} job={job} />
          ))}
        </ul>
      )}
    </SectionCard>
  );
}

export function MuseScreen() {
  const bridge = useMuseBridge();
  return (
    <div className="space-y-6">
      <PageHeader
        title="Muse video"
        description="Claude Desktop makes videos with muse.ai through MCP tools; the renders run in your signed-in Chrome via the cli-router Muse bridge extension."
      />
      {bridge.error != null && !bridge.data && (
        <ErrorBanner error={bridge.error} onRetry={() => bridge.refetch()} />
      )}
      {!bridge.data && bridge.error == null && <PageSkeleton rows={4} />}
      {bridge.data && (
        <>
          <StatusSection info={bridge.data} />
          <ClaudeDesktopSection info={bridge.data} />
          <ExtensionSection info={bridge.data} />
          <TimeoutSection info={bridge.data} />
          <RecentSection info={bridge.data} />
        </>
      )}
    </div>
  );
}
