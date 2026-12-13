import { ArrowDown, ArrowUp, Plus, Trash2, X } from "lucide-react";
import { useMemo } from "react";
import { useConfig, useUpdateModels } from "@/api/queries";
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
import {
  type AliasDraft,
  newAlias,
  newTarget,
  type TargetDraft,
  toModelsDraft,
  toModelsSection,
  validateModels,
} from "./modelsModel";
import { moveItem, STRATEGIES, type Strategy } from "./routingModel";

export function ModelsScreen() {
  const config = useConfig();
  const update = useUpdateModels();
  const server = useMemo(
    () => (config.data ? toModelsDraft(config.data) : null),
    [config.data],
  );
  const { draft, dirty, showErrors, edit, discard, revealErrors, saved } =
    useSectionDraft(server, (d) => JSON.stringify(toModelsSection(d)), update);
  const providers = (config.data?.providers ?? []).map((p) => p.name);
  const errors = draft ? validateModels(draft) : [];

  const editAlias = (index: number, patch: Partial<AliasDraft>) =>
    draft && edit(draft.map((a, i) => (i === index ? { ...a, ...patch } : a)));

  const save = () => {
    if (!draft) return;
    revealErrors();
    if (errors.some(Boolean)) return;
    update.mutate(toModelsSection(draft), { onSuccess: () => saved(draft) });
  };

  return (
    <div className="space-y-6">
      <UnsavedGuard dirty={dirty} />
      <header className="flex items-center justify-between gap-4">
        <h1 className="font-semibold text-2xl">Models</h1>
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
        <section className="space-y-3">
          <div className="flex items-center justify-between">
            <p className="text-muted-foreground text-sm">
              An alias is a model name clients can ask for. The proxy sends it
              to the targets below, rewriting the model for each one. Aliases
              are checked before routing rules.
            </p>
            <Button
              variant="outline"
              onClick={() => edit([...draft, newAlias(providers[0] ?? "")])}
            >
              <Plus aria-hidden />
              Add model
            </Button>
          </div>
          {draft.length === 0 && (
            <p className="text-muted-foreground text-sm">
              No model aliases yet.
            </p>
          )}
          <ol className="space-y-3">
            {draft.map((alias, i) => (
              <AliasRow
                key={alias.key}
                alias={alias}
                index={i}
                providers={providers}
                error={showErrors ? errors[i] : undefined}
                onChange={(patch) => editAlias(i, patch)}
                onDelete={() => edit(draft.filter((_, j) => j !== i))}
              />
            ))}
          </ol>
        </section>
      )}
    </div>
  );
}

type AliasRowProps = {
  alias: AliasDraft;
  index: number;
  providers: readonly string[];
  error: string | undefined;
  onChange: (patch: Partial<AliasDraft>) => void;
  onDelete: () => void;
};

function AliasRow({
  alias,
  index,
  providers,
  error,
  onChange,
  onDelete,
}: AliasRowProps) {
  const n = index + 1;
  const editTarget = (t: number, patch: Partial<TargetDraft>) =>
    onChange({
      targets: alias.targets.map((x, j) => (j === t ? { ...x, ...patch } : x)),
    });
  return (
    <li className="space-y-3 rounded-lg border p-3">
      <div className="flex items-center gap-2">
        <Badge variant="outline">{n}</Badge>
        <Input
          aria-label={`Alias name, model ${n}`}
          placeholder="Alias, e.g. smart"
          value={alias.name}
          onChange={(e) => onChange({ name: e.target.value })}
        />
        <NativeSelect
          aria-label={`Strategy, model ${n}`}
          value={alias.strategy}
          onChange={(e) => onChange({ strategy: e.target.value as Strategy })}
        >
          {STRATEGIES.map((s) => (
            <NativeSelectOption key={s.value} value={s.value}>
              {s.label}
            </NativeSelectOption>
          ))}
        </NativeSelect>
        <Button
          size="icon"
          variant="ghost"
          aria-label={`Delete model ${n}`}
          onClick={onDelete}
        >
          <Trash2 aria-hidden />
        </Button>
      </div>
      <ol className="space-y-2">
        {alias.targets.map((target, t) => {
          const label = `model ${n} target ${t + 1}`;
          return (
            <li
              key={target.key}
              className="grid grid-cols-[1fr_1fr_auto_auto_auto] items-center gap-2"
            >
              <ProviderSelect
                label={`Provider, ${label}`}
                value={target.provider}
                providers={providers}
                onChange={(provider) => editTarget(t, { provider })}
              />
              <Input
                aria-label={`Upstream model, ${label}`}
                placeholder="Upstream model, e.g. glm-5"
                value={target.model}
                onChange={(e) => editTarget(t, { model: e.target.value })}
              />
              <Button
                size="icon"
                variant="ghost"
                aria-label={`Move target ${t + 1} up, model ${n}`}
                disabled={t === 0}
                onClick={() =>
                  onChange({ targets: moveItem(alias.targets, t, -1) })
                }
              >
                <ArrowUp aria-hidden />
              </Button>
              <Button
                size="icon"
                variant="ghost"
                aria-label={`Move target ${t + 1} down, model ${n}`}
                disabled={t === alias.targets.length - 1}
                onClick={() =>
                  onChange({ targets: moveItem(alias.targets, t, 1) })
                }
              >
                <ArrowDown aria-hidden />
              </Button>
              <Button
                size="icon"
                variant="ghost"
                aria-label={`Remove target ${t + 1}, model ${n}`}
                onClick={() =>
                  onChange({
                    targets: alias.targets.filter((_, j) => j !== t),
                  })
                }
              >
                <X aria-hidden />
              </Button>
            </li>
          );
        })}
      </ol>
      <Button
        variant="outline"
        size="sm"
        aria-label={`Add target, model ${n}`}
        onClick={() =>
          onChange({ targets: [...alias.targets, newTarget(providers[0])] })
        }
      >
        <Plus aria-hidden />
        Add target
      </Button>
      {error && <p className="text-destructive text-sm">{error}</p>}
    </li>
  );
}
