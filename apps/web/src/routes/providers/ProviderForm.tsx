import { type FormEvent, useState } from "react";
import { ErrorBanner } from "@/components/ErrorBanner";
import { Button } from "@/components/ui/button";
import { DialogFooter } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { AuthSection } from "./AuthSection";
import { EndpointSection } from "./EndpointSection";
import { Field, SelectField } from "./fields";
import {
  emptyFormValues,
  formValuesFromProvider,
  PROVIDER_MODES,
  type ProviderFormErrors,
  type ProviderFormValues,
  type ProviderKindInfo,
  type ProviderMode,
  type ProviderPayload,
  switchKind,
  toProviderPayload,
  validateProviderForm,
} from "./providerModel";
import { ThinkingSection } from "./ThinkingSection";

export type ProviderFormResult = ReturnType<typeof toProviderPayload>;

type ProviderFormProps = {
  /** Non-empty list from `GET /admin/provider-kinds`. */
  kinds: ProviderKindInfo[];
  /** Names of every configured provider. */
  providerNames: string[];
  /** The provider being edited; absent when adding. */
  stored?: ProviderPayload;
  pending: boolean;
  /** Error from the last save; the form keeps its values. */
  error: unknown;
  onSubmit: (result: ProviderFormResult) => void;
  onCancel: () => void;
};

const MODE_LABELS: Record<ProviderMode, string> = {
  enabled: "Enabled",
  monitor: "Monitor (usage only, never routed)",
  disabled: "Disabled",
};

export function ProviderForm({
  kinds,
  providerNames,
  stored,
  pending,
  error,
  onSubmit,
  onCancel,
}: ProviderFormProps) {
  const findKind = (k: string) => kinds.find((info) => info.kind === k);
  const [values, setValues] = useState<ProviderFormValues>(() =>
    stored
      ? formValuesFromProvider(stored, findKind(stored.kind))
      : emptyFormValues(kinds[0]),
  );
  const [errors, setErrors] = useState<ProviderFormErrors>({});
  const kind = findKind(values.kind) ?? kinds[0];

  const onChange = (patch: Partial<ProviderFormValues>) =>
    setValues((v) => ({ ...v, ...patch }));

  const onKindChange = (next: string) => {
    const nextKind = findKind(next);
    if (nextKind) setValues((v) => switchKind(v, findKind(v.kind), nextKind));
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const found = validateProviderForm(values, {
      existingNames: providerNames.filter((n) => n !== stored?.name),
      storedAuthType: stored?.auth?.type,
    });
    setErrors(found);
    if (Object.keys(found).length === 0) {
      onSubmit(toProviderPayload(values, kind, stored));
    }
  };

  const sectionProps = { values, kind, errors, onChange };

  return (
    <form className="grid gap-5" onSubmit={submit} noValidate>
      <fieldset className="grid gap-3">
        <Field
          label="Name"
          error={errors.name}
          hint={stored ? "Names can't be changed." : undefined}
        >
          {(id, describedBy) => (
            <Input
              id={id}
              value={values.name}
              readOnly={stored !== undefined}
              aria-describedby={describedBy}
              aria-invalid={errors.name ? true : undefined}
              onChange={(e) => onChange({ name: e.target.value })}
            />
          )}
        </Field>
        <div className="grid grid-cols-2 gap-3">
          <SelectField
            label="Kind"
            value={values.kind}
            options={kinds.map((k) => ({ value: k.kind, label: k.label }))}
            onChange={onKindChange}
          />
          <SelectField
            label="Mode"
            value={values.mode}
            options={PROVIDER_MODES.map((m) => ({
              value: m,
              label: MODE_LABELS[m],
            }))}
            onChange={(mode) => onChange({ mode: mode as ProviderMode })}
          />
        </div>
      </fieldset>
      <AuthSection {...sectionProps} storedAuth={stored?.auth} />
      <EndpointSection {...sectionProps} />
      <ThinkingSection {...sectionProps} />
      {error != null && <ErrorBanner error={error} title="Not saved" />}
      <DialogFooter>
        <Button
          type="button"
          variant="outline"
          onClick={onCancel}
          disabled={pending}
        >
          Cancel
        </Button>
        <Button type="submit" disabled={pending}>
          {pending ? "Saving…" : "Save"}
        </Button>
      </DialogFooter>
    </form>
  );
}
