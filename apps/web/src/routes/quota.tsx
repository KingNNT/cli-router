import { Plus, Trash2 } from "lucide-react";
import { useMemo, useState } from "react";
import { useConfig, useUpdateQuota } from "@/api/queries";
import { ErrorBanner } from "@/components/ErrorBanner";
import { ProviderSelect } from "@/components/ProviderSelect";
import { SaveBar } from "@/components/SaveBar";
import { UnsavedGuard } from "@/components/UnsavedGuard";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  NativeSelect,
  NativeSelectOption,
} from "@/components/ui/native-select";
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
  const providers = (config.data?.providers ?? []).map((p) => p.name);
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
        },
      },
    );
  };

  return (
    <div className="space-y-6">
      <UnsavedGuard dirty={dirty} />
      <header className="flex items-center justify-between gap-4">
        <h1 className="font-semibold text-2xl">Quota</h1>
        <SaveBar
          dirty={dirty}
          pending={update.isPending}
          onSave={save}
          onDiscard={discard}
        />
      </header>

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
      {config.isPending && !config.error && (
        <p className="text-muted-foreground text-sm">Loading…</p>
      )}

      {rules && (
        <section className="space-y-3">
          <div className="flex items-center justify-between">
            <p className="text-muted-foreground text-sm">
              Leave a limit empty to leave it unlimited.
            </p>
            <Button
              variant="outline"
              onClick={() => edit([...rules, newQuota(providers[0] ?? "")])}
            >
              <Plus aria-hidden />
              Add quota rule
            </Button>
          </div>
          {rules.length === 0 && (
            <p className="text-muted-foreground text-sm">
              No quota rules yet. Add one to cap a provider's usage.
            </p>
          )}
          <ol className="space-y-3">
            {rules.map((rule, i) => (
              <QuotaRow
                key={rule.key}
                rule={rule}
                index={i}
                providers={providers}
                error={showErrors ? errors[i] : undefined}
                onChange={(patch) => editRule(i, patch)}
                onDelete={() => edit(rules.filter((_, j) => j !== i))}
              />
            ))}
          </ol>
        </section>
      )}
    </div>
  );
}

type QuotaRowProps = {
  rule: QuotaDraft;
  index: number;
  providers: readonly string[];
  error: string | undefined;
  onChange: (patch: Partial<QuotaDraft>) => void;
  onDelete: () => void;
};

function QuotaRow({
  rule,
  index,
  providers,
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
    <li className="space-y-3 rounded-lg border p-3">
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-[1fr_auto_auto_auto]">
        <ProviderSelect
          label={`Provider, rule ${n}`}
          value={rule.provider}
          providers={providers}
          onChange={(provider) => onChange({ provider })}
        />
        <NativeSelect
          aria-label={`Window, rule ${n}`}
          value={rule.windowKind}
          onChange={(e) =>
            onChange({
              windowKind: e.target.value as QuotaDraft["windowKind"],
            })
          }
        >
          {rule.windowKind === "custom" && (
            <NativeSelectOption value="custom">
              custom: {rule.rawWindow}
            </NativeSelectOption>
          )}
          <NativeSelectOption value="rolling">Rolling</NativeSelectOption>
          <NativeSelectOption value="calendar">Calendar</NativeSelectOption>
        </NativeSelect>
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
          <NativeSelect
            aria-label={`Calendar unit, rule ${n}`}
            value={rule.calendar}
            onChange={(e) =>
              onChange({ calendar: e.target.value as CalendarUnit })
            }
          >
            {CALENDAR_UNITS.map((u) => (
              <NativeSelectOption key={u} value={u}>
                {u}
              </NativeSelectOption>
            ))}
          </NativeSelect>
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
