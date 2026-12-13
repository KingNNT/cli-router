import { ArrowDown, ArrowUp, Plus, Trash2, X } from "lucide-react";
import { useMemo } from "react";
import { useConfig, useUpdateRouting } from "@/api/queries";
import { ErrorBanner } from "@/components/ErrorBanner";
import { ProviderSelect } from "@/components/ProviderSelect";
import { SaveBar } from "@/components/SaveBar";
import { UnsavedGuard } from "@/components/UnsavedGuard";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  NativeSelect,
  NativeSelectOption,
} from "@/components/ui/native-select";
import { useSectionDraft } from "@/components/useSectionDraft";
import { CheckboxField, Field } from "./providers/fields";
import {
  hasRoutingErrors,
  moveItem,
  newRule,
  type RuleDraft,
  STRATEGIES,
  type Strategy,
  toRoutingDraft,
  toRoutingSection,
  validateRouting,
} from "./routingModel";

export function RoutingScreen() {
  const config = useConfig();
  const update = useUpdateRouting();
  const server = useMemo(
    () => (config.data ? toRoutingDraft(config.data) : null),
    [config.data],
  );
  const { draft, dirty, showErrors, edit, discard, revealErrors, saved } =
    useSectionDraft(server, (d) => JSON.stringify(toRoutingSection(d)), update);
  const providers = (config.data?.providers ?? []).map((p) => p.name);
  const errors = draft ? validateRouting(draft) : null;

  const editRule = (index: number, patch: Partial<RuleDraft>) =>
    draft &&
    edit({
      ...draft,
      rules: draft.rules.map((r, i) => (i === index ? { ...r, ...patch } : r)),
    });

  const save = () => {
    if (!draft || !errors) return;
    revealErrors();
    if (hasRoutingErrors(errors)) return;
    update.mutate(toRoutingSection(draft), { onSuccess: () => saved(draft) });
  };

  return (
    <div className="space-y-6">
      <UnsavedGuard dirty={dirty} />
      <header className="flex items-center justify-between gap-4">
        <h1 className="font-semibold text-2xl">Routing</h1>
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
      {config.isPending && !config.error && (
        <p className="text-muted-foreground text-sm">Loading…</p>
      )}

      {draft && (
        <>
          <section className="space-y-3">
            <div className="flex items-center justify-between">
              <h2 className="font-medium text-lg">Rules</h2>
              <Button
                variant="outline"
                onClick={() =>
                  edit({
                    ...draft,
                    rules: [...draft.rules, newRule(providers[0] ?? "")],
                  })
                }
              >
                <Plus aria-hidden />
                Add rule
              </Button>
            </div>
            <p className="text-muted-foreground text-sm">
              The first rule whose model glob matches a request is used. Order
              matters.
            </p>
            {showErrors && errors?.section && (
              <p className="text-destructive text-sm">{errors.section}</p>
            )}
            <ol className="space-y-3">
              {draft.rules.map((rule, i) => (
                <RuleRow
                  key={rule.key}
                  rule={rule}
                  index={i}
                  last={i === draft.rules.length - 1}
                  providers={providers}
                  error={showErrors ? errors?.rules[i] : undefined}
                  onChange={(patch) => editRule(i, patch)}
                  onMove={(delta) =>
                    edit({ ...draft, rules: moveItem(draft.rules, i, delta) })
                  }
                  onDelete={() =>
                    edit({
                      ...draft,
                      rules: draft.rules.filter((_, j) => j !== i),
                    })
                  }
                />
              ))}
            </ol>
          </section>

          <section className="space-y-3">
            <h2 className="font-medium text-lg">Retries and timeout</h2>
            <div className="grid max-w-xl grid-cols-1 gap-3 sm:grid-cols-2">
              <Field
                label="Retries"
                hint="Extra attempts after a 429, 5xx, 529, network error or timeout."
                error={showErrors ? errors?.retries : undefined}
              >
                {(id, describedBy) => (
                  <Input
                    id={id}
                    aria-describedby={describedBy}
                    inputMode="numeric"
                    value={draft.retries}
                    onChange={(e) =>
                      edit({ ...draft, retries: e.target.value })
                    }
                  />
                )}
              </Field>
              <Field
                label="Request timeout (seconds)"
                hint="Per attempt, until the upstream starts answering. Empty means no limit."
                error={showErrors ? errors?.timeout : undefined}
              >
                {(id, describedBy) => (
                  <Input
                    id={id}
                    aria-describedby={describedBy}
                    inputMode="numeric"
                    value={draft.timeout}
                    onChange={(e) =>
                      edit({ ...draft, timeout: e.target.value })
                    }
                  />
                )}
              </Field>
            </div>
          </section>

          <section className="space-y-3">
            <h2 className="font-medium text-lg">Affinity</h2>
            <CheckboxField
              label="Sticky sessions"
              checked={draft.affinityEnabled}
              onChange={(affinityEnabled) =>
                edit({ ...draft, affinityEnabled })
              }
            />
            <Field
              label="Affinity headers"
              hint="One header name per line. Requests with the same values stick to the same account."
            >
              {(id, describedBy) => (
                <textarea
                  id={id}
                  aria-describedby={describedBy}
                  rows={3}
                  className="w-full rounded-lg border border-input bg-transparent px-2.5 py-1.5 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50"
                  value={draft.affinityHeaders}
                  onChange={(e) =>
                    edit({ ...draft, affinityHeaders: e.target.value })
                  }
                />
              )}
            </Field>
          </section>
        </>
      )}
    </div>
  );
}

type RuleRowProps = {
  rule: RuleDraft;
  index: number;
  last: boolean;
  providers: readonly string[];
  error: string | undefined;
  onChange: (patch: Partial<RuleDraft>) => void;
  onMove: (delta: -1 | 1) => void;
  onDelete: () => void;
};

function RuleRow({
  rule,
  index,
  last,
  providers,
  error,
  onChange,
  onMove,
  onDelete,
}: RuleRowProps) {
  const n = index + 1;
  const fallbackChoices = providers.filter(
    (p) => p !== rule.provider && !rule.fallback.includes(p),
  );
  return (
    <li className="space-y-3 rounded-lg border p-3">
      <div className="flex items-center gap-2">
        <Badge variant="outline">{n}</Badge>
        <Input
          aria-label={`Match model, rule ${n}`}
          placeholder="Model glob, e.g. claude-*"
          value={rule.model}
          onChange={(e) => onChange({ model: e.target.value })}
        />
        <Button
          size="icon"
          variant="ghost"
          aria-label={`Move rule ${n} up`}
          disabled={index === 0}
          onClick={() => onMove(-1)}
        >
          <ArrowUp aria-hidden />
        </Button>
        <Button
          size="icon"
          variant="ghost"
          aria-label={`Move rule ${n} down`}
          disabled={last}
          onClick={() => onMove(1)}
        >
          <ArrowDown aria-hidden />
        </Button>
        <Button
          size="icon"
          variant="ghost"
          aria-label={`Delete rule ${n}`}
          onClick={onDelete}
        >
          <Trash2 aria-hidden />
        </Button>
      </div>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
        <ProviderSelect
          label={`Provider, rule ${n}`}
          value={rule.provider}
          providers={providers}
          onChange={(provider) =>
            onChange({
              provider,
              fallback: rule.fallback.filter((f) => f !== provider),
            })
          }
        />
        <NativeSelect
          aria-label={`Strategy, rule ${n}`}
          className="w-full"
          value={rule.strategy}
          onChange={(e) => onChange({ strategy: e.target.value as Strategy })}
        >
          {STRATEGIES.map((s) => (
            <NativeSelectOption key={s.value} value={s.value}>
              {s.label}
            </NativeSelectOption>
          ))}
        </NativeSelect>
        <Input
          aria-label={`Priority, rule ${n}`}
          placeholder="Priority (optional)"
          inputMode="numeric"
          value={rule.priority}
          onChange={(e) => onChange({ priority: e.target.value })}
        />
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {rule.fallback.map((name) => (
          <Badge key={name} variant="secondary" className="gap-1">
            {name}
            <button
              type="button"
              aria-label={`Remove fallback ${name}`}
              onClick={() =>
                onChange({ fallback: rule.fallback.filter((f) => f !== name) })
              }
            >
              <X className="size-3" aria-hidden />
            </button>
          </Badge>
        ))}
        <NativeSelect
          aria-label={`Add fallback, rule ${n}`}
          value=""
          onChange={(e) =>
            e.target.value &&
            onChange({ fallback: [...rule.fallback, e.target.value] })
          }
        >
          <NativeSelectOption value="">Add fallback…</NativeSelectOption>
          {fallbackChoices.map((p) => (
            <NativeSelectOption key={p} value={p}>
              {p}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      </div>
      {error && <p className="text-destructive text-sm">{error}</p>}
    </li>
  );
}
