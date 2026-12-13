import { ArrowDown, ArrowUp, Boxes, Plus, Trash2, X } from "lucide-react";
import { useMemo } from "react";
import { useConfig, useUpdateModels } from "@/api/queries";
import { ErrorBanner } from "@/components/ErrorBanner";
import { ListEmpty } from "@/components/ListEmpty";
import { notifySaved, notifySaveFailed } from "@/components/notify";
import { OptionSelect } from "@/components/OptionSelect";
import { PageHeader } from "@/components/PageHeader";
import { PageSkeleton } from "@/components/PageSkeleton";
import { ProviderSelect } from "@/components/ProviderSelect";
import { SaveBar } from "@/components/SaveBar";
import { UnsavedGuard } from "@/components/UnsavedGuard";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardFooter,
  CardHeader,
} from "@/components/ui/card";
import { Input } from "@/components/ui/input";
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
    update.mutate(toModelsSection(draft), {
      onSuccess: () => {
        saved(draft);
        notifySaved("Models");
      },
      onError: (e) => notifySaveFailed("Models", e),
    });
  };

  const addAlias = () =>
    draft && edit([...draft, newAlias(providers[0] ?? "")]);

  return (
    <>
      <UnsavedGuard dirty={dirty} />
      <PageHeader
        title="Models"
        description="An alias is a model name clients can ask for. The proxy sends it to the targets in order, rewriting the model for each one. Aliases are checked before routing rules."
        actions={
          draft && (
            <Button onClick={addAlias}>
              <Plus aria-hidden />
              Add model
            </Button>
          )
        }
      />

      {config.error && (
        <ErrorBanner error={config.error} onRetry={() => config.refetch()} />
      )}
      {update.isError && <ErrorBanner error={update.error} title="Not saved" />}
      {config.isPending && !config.error && <PageSkeleton />}

      {draft && draft.length === 0 && (
        <ListEmpty
          icon={Boxes}
          title="No model aliases yet"
          description="Give clients one name, like “smart”, and serve it from one or more providers."
        />
      )}

      {draft && draft.length > 0 && (
        <ol className="space-y-4">
          {draft.map((alias, i) => (
            <AliasCard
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

type AliasCardProps = {
  alias: AliasDraft;
  index: number;
  providers: readonly string[];
  error: string | undefined;
  onChange: (patch: Partial<AliasDraft>) => void;
  onDelete: () => void;
};

function AliasCard({
  alias,
  index,
  providers,
  error,
  onChange,
  onDelete,
}: AliasCardProps) {
  const n = index + 1;
  const editTarget = (t: number, patch: Partial<TargetDraft>) =>
    onChange({
      targets: alias.targets.map((x, j) => (j === t ? { ...x, ...patch } : x)),
    });
  return (
    <li>
      <Card>
        <CardHeader className="flex flex-row items-center gap-2">
          <Input
            aria-label={`Alias name, model ${n}`}
            placeholder="Alias, e.g. smart"
            className="max-w-xs font-mono font-medium"
            value={alias.name}
            onChange={(e) => onChange({ name: e.target.value })}
          />
          <OptionSelect
            label={`Strategy, model ${n}`}
            className="w-40"
            value={alias.strategy}
            options={STRATEGIES}
            onChange={(strategy) =>
              onChange({ strategy: strategy as Strategy })
            }
          />
          <Button
            size="icon"
            variant="ghost"
            className="ml-auto"
            aria-label={`Delete model ${n}`}
            onClick={onDelete}
          >
            <Trash2 aria-hidden />
          </Button>
        </CardHeader>
        <CardContent>
          <ol className="space-y-2">
            {alias.targets.map((target, t) => {
              const label = `model ${n} target ${t + 1}`;
              return (
                <li
                  key={target.key}
                  className="grid grid-cols-[1.5rem_1fr_1fr_auto] items-center gap-2"
                >
                  <span className="text-right text-muted-foreground text-xs tabular-nums">
                    {t + 1}
                  </span>
                  <ProviderSelect
                    label={`Provider, ${label}`}
                    value={target.provider}
                    providers={providers}
                    onChange={(provider) => editTarget(t, { provider })}
                  />
                  <Input
                    aria-label={`Upstream model, ${label}`}
                    placeholder="Upstream model, e.g. glm-5"
                    className="font-mono"
                    value={target.model}
                    onChange={(e) => editTarget(t, { model: e.target.value })}
                  />
                  <div className="flex">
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
                  </div>
                </li>
              );
            })}
          </ol>
          {error && <p className="mt-3 text-destructive text-sm">{error}</p>}
        </CardContent>
        <CardFooter>
          <Button
            variant="outline"
            size="sm"
            aria-label={`Add target, model ${n}`}
            onClick={() =>
              onChange({
                targets: [...alias.targets, newTarget(providers[0])],
              })
            }
          >
            <Plus aria-hidden />
            Add target
          </Button>
        </CardFooter>
      </Card>
    </li>
  );
}
