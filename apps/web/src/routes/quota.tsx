import { Gauge, Plus, Trash2 } from "lucide-react";
import { useMemo, useState } from "react";
import { useConfig, useUpdateQuota } from "@/api/queries";
import { CredentialPicker } from "@/components/CredentialPicker";
import { ErrorBanner } from "@/components/ErrorBanner";
import { ListEmpty } from "@/components/ListEmpty";
import { notifySaved, notifySaveFailed } from "@/components/notify";
import { OptionSelect } from "@/components/OptionSelect";
import { PageHeader } from "@/components/PageHeader";
import { PageSkeleton } from "@/components/PageSkeleton";
import { SaveBar } from "@/components/SaveBar";
import { UnsavedGuard } from "@/components/UnsavedGuard";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useSectionDraft } from "@/components/useSectionDraft";
import {
  CALENDAR_UNITS,
  type CalendarUnit,
  newQuota,
  type QuotaDraft,
  toQuotaDraft,
  toQuotaPayload,
  validateQuota,
} from "./quotaModel";

export function QuotaScreen() {
  const config = useConfig();
  const update = useUpdateQuota();
  const [restartNeeded, setRestartNeeded] = useState(false);
  const server = useMemo(
    () => (config.data ? (config.data.quota ?? []).map(toQuotaDraft) : null),
    [config.data],
  );
  const section = (list: QuotaDraft[]) => list.map(toQuotaPayload);
  const {
    draft: rules,
    dirty,
    showErrors,
    edit,
    discard,
    revealErrors,
    saved,
  } = useSectionDraft(server, (d) => JSON.stringify(section(d)), update);
  const credentials = (config.data?.credentials ?? []).map((p) => p.name);
  const errors = rules?.map(validateQuota) ?? [];

  const editRule = (index: number, patch: Partial<QuotaDraft>) =>
    rules && edit(rules.map((r, i) => (i === index ? { ...r, ...patch } : r)));

  const save = () => {
    if (!rules) return;
    revealErrors();
    if (errors.some(Boolean)) return;
    update.mutate(
      { quota: section(rules) },
      {
        onSuccess: () => {
          saved(rules);
          setRestartNeeded(true);
          notifySaved("Quota");
        },
        onError: (e) => notifySaveFailed("Quota", e),
      },
    );
  };

  return (
    <>
      <UnsavedGuard dirty={dirty} />
      <PageHeader
        title="Quota"
        description="Cap how much each credential is used per time window. Leave a limit empty for unlimited."
        actions={
          rules && (
            <Button
              onClick={() => edit([...rules, newQuota(credentials[0] ?? "")])}
            >
              <Plus aria-hidden />
              Add quota rule
            </Button>
          )
        }
      />

      {config.error && (
        <ErrorBanner error={config.error} onRetry={() => config.refetch()} />
      )}
      {update.isError && <ErrorBanner error={update.error} title="Not saved" />}
      {restartNeeded && (
        <Alert>
          <AlertTitle>Restart required</AlertTitle>
          <AlertDescription>
            The saved quota rules take effect after the proxy is restarted.
            Until then the proxy keeps enforcing its current rules, and the
            Account screen keeps showing them.
          </AlertDescription>
        </Alert>
      )}
      {config.isPending && !config.error && <PageSkeleton />}

      {rules && rules.length === 0 && (
        <ListEmpty
          icon={Gauge}
          title="No quota rules yet"
          description="Add one to cap a credential's usage."
        />
      )}
      {rules && rules.length > 0 && (
        <ol className="space-y-4">
          {rules.map((rule, i) => (
            <QuotaRow
              key={rule.key}
              rule={rule}
              index={i}
              credentials={credentials}
              error={showErrors ? errors[i] : undefined}
              onChange={(patch) => editRule(i, patch)}
              onDelete={() => edit(rules.filter((_, j) => j !== i))}
            />
          ))}
        </ol>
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

type QuotaRowProps = {
  rule: QuotaDraft;
  index: number;
  credentials: readonly string[];
  error: string | undefined;
  onChange: (patch: Partial<QuotaDraft>) => void;
  onDelete: () => void;
};

function QuotaRow({
  rule,
  index,
  credentials,
  error,
  onChange,
  onDelete,
}: QuotaRowProps) {
  const n = index + 1;
  const limitInput = (
    label: string,
    field: "maxRequests" | "maxInputTokens" | "maxOutputTokens",
  ) => (
    <Input
      aria-label={`${label}, rule ${n}`}
      placeholder={label}
      inputMode="numeric"
      value={rule[field]}
      onChange={(e) => onChange({ [field]: e.target.value })}
    />
  );
  return (
    <li className="space-y-3 rounded-xl border bg-card p-4 text-card-foreground">
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-[1fr_auto_auto_auto]">
        <CredentialPicker
          label={`Credential, rule ${n}`}
          value={rule.provider}
          credentials={credentials}
          onChange={(provider) => onChange({ provider })}
        />
        <OptionSelect
          label={`Window, rule ${n}`}
          className="w-36"
          value={rule.windowKind}
          options={[
            ...(rule.windowKind === "custom"
              ? [{ value: "custom", label: `custom: ${rule.rawWindow}` }]
              : []),
            { value: "rolling", label: "Rolling" },
            { value: "calendar", label: "Calendar" },
          ]}
          onChange={(v) =>
            onChange({ windowKind: v as QuotaDraft["windowKind"] })
          }
        />
        {rule.windowKind === "custom" ? (
          <span aria-hidden />
        ) : rule.windowKind === "rolling" ? (
          <Input
            aria-label={`Rolling window, rule ${n}`}
            placeholder="5h"
            className="w-24"
            value={rule.rolling}
            onChange={(e) => onChange({ rolling: e.target.value })}
          />
        ) : (
          <OptionSelect
            label={`Calendar unit, rule ${n}`}
            className="w-28"
            value={rule.calendar}
            options={CALENDAR_UNITS.map((u) => ({ value: u, label: u }))}
            onChange={(v) => onChange({ calendar: v as CalendarUnit })}
          />
        )}
        <Button
          size="icon"
          variant="ghost"
          aria-label={`Delete rule ${n}`}
          onClick={onDelete}
        >
          <Trash2 aria-hidden />
        </Button>
      </div>
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
        {limitInput("Max requests", "maxRequests")}
        {limitInput("Max input tokens", "maxInputTokens")}
        {limitInput("Max output tokens", "maxOutputTokens")}
        <Input
          aria-label={`Warn %, rule ${n}`}
          placeholder="Warn %"
          inputMode="numeric"
          value={rule.warnPct}
          onChange={(e) => onChange({ warnPct: e.target.value })}
        />
      </div>
      {error && <p className="text-destructive text-sm">{error}</p>}
    </li>
  );
}
