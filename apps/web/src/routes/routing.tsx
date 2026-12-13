import { ArrowDown, ArrowUp, Plus, Trash2, Waypoints } from "lucide-react";
import { useMemo } from "react";
import { useConfig, useUpdateRouting } from "@/api/queries";
import { ErrorBanner } from "@/components/ErrorBanner";
import { ListEmpty } from "@/components/ListEmpty";
import { notifySaved, notifySaveFailed } from "@/components/notify";
import { OptionSelect } from "@/components/OptionSelect";
import { PageHeader } from "@/components/PageHeader";
import { PageSkeleton } from "@/components/PageSkeleton";
import { ProviderSelect } from "@/components/ProviderSelect";
import { RemovableBadge } from "@/components/RemovableBadge";
import { SaveBar } from "@/components/SaveBar";
import { SectionCard } from "@/components/SectionCard";
import { UnsavedGuard } from "@/components/UnsavedGuard";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { useSectionDraft } from "@/components/useSectionDraft";
import { Field, SwitchField } from "./providers/fields";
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
    update.mutate(toRoutingSection(draft), {
      onSuccess: () => {
        saved(draft);
        notifySaved("Routing");
      },
      onError: (e) => notifySaveFailed("Routing", e),
    });
  };

  const addRule = () =>
    draft &&
    edit({ ...draft, rules: [...draft.rules, newRule(providers[0] ?? "")] });

  return (
    <>
      <UnsavedGuard dirty={dirty} />
      <PageHeader
        title="Routing"
        description="Which provider serves a model. Model aliases are checked first, then provider/model namespaces, then these rules."
      />

      {config.error && (
        <ErrorBanner error={config.error} onRetry={() => config.refetch()} />
      )}
      {update.isError && <ErrorBanner error={update.error} title="Not saved" />}
      {config.isPending && !config.error && <PageSkeleton />}

      {draft && (
        <>
          <SectionCard
            title="Rules"
            description="The first rule whose model glob matches a request is used. Order matters."
            action={
              <Button variant="outline" size="sm" onClick={addRule}>
                <Plus aria-hidden />
                Add rule
              </Button>
            }
          >
            {showErrors && errors?.section && (
              <p className="text-destructive text-sm">{errors.section}</p>
            )}
            {draft.rules.length === 0 ? (
              <ListEmpty
                icon={Waypoints}
                title="No routing rules"
                description="Add a rule to send models to a provider."
              />
            ) : (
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
            )}
          </SectionCard>

          <SectionCard
            title="Retries and timeout"
            description="Apply to every rule and alias."
          >
            <div className="grid max-w-xl grid-cols-1 gap-4 sm:grid-cols-2">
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
          </SectionCard>

          <SectionCard
            title="Session affinity"
            description="Keep a conversation on the same account when a pool has several."
          >
            <SwitchField
              label="Sticky sessions"
              hint="Requests with the same header values go to the same provider."
              checked={draft.affinityEnabled}
              onChange={(affinityEnabled) =>
                edit({ ...draft, affinityEnabled })
              }
            />
            <Field label="Affinity headers" hint="One header name per line.">
              {(id, describedBy) => (
                <Textarea
                  id={id}
                  aria-describedby={describedBy}
                  rows={3}
                  className="max-w-xl font-mono"
                  value={draft.affinityHeaders}
                  onChange={(e) =>
                    edit({ ...draft, affinityHeaders: e.target.value })
                  }
                />
              )}
            </Field>
          </SectionCard>
        </>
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
    <li className="space-y-3 rounded-lg border bg-muted/30 p-3">
      <div className="flex items-center gap-2">
        <Badge variant="outline" className="tabular-nums">
          {n}
        </Badge>
        <Input
          aria-label={`Match model, rule ${n}`}
          placeholder="Model glob, e.g. claude-*"
          className="font-mono"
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
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-[2fr_1fr_1fr]">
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
        <OptionSelect
          label={`Strategy, rule ${n}`}
          value={rule.strategy}
          options={STRATEGIES}
          onChange={(strategy) => onChange({ strategy: strategy as Strategy })}
        />
        <Input
          aria-label={`Priority, rule ${n}`}
          placeholder="Priority (optional)"
          inputMode="numeric"
          value={rule.priority}
          onChange={(e) => onChange({ priority: e.target.value })}
        />
      </div>
      {(rule.fallback.length > 0 || fallbackChoices.length > 0) && (
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-muted-foreground text-xs">Fallback</span>
          {rule.fallback.map((name) => (
            <RemovableBadge
              key={name}
              label={name}
              removeLabel={`Remove fallback ${name}`}
              onRemove={() =>
                onChange({ fallback: rule.fallback.filter((f) => f !== name) })
              }
            />
          ))}
          {fallbackChoices.length > 0 && (
            <OptionSelect
              label={`Add fallback, rule ${n}`}
              size="sm"
              className="w-44"
              placeholder="Add fallback…"
              value=""
              options={fallbackChoices.map((p) => ({ value: p, label: p }))}
              onChange={(p) =>
                p && onChange({ fallback: [...rule.fallback, p] })
              }
            />
          )}
        </div>
      )}
      {error && <p className="text-destructive text-sm">{error}</p>}
    </li>
  );
}
