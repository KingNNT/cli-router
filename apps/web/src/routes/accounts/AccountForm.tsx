import { type FormEvent, useState } from "react";
import { ErrorBanner } from "@/components/ErrorBanner";
import { Button } from "@/components/ui/button";
import { DialogFooter } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { AuthSection } from "./AuthSection";
import {
  type AccountFormErrors,
  type AccountFormValues,
  CREDENTIAL_MODES,
  type CredentialKindInfo,
  type CredentialMode,
  type CredentialPayload,
  emptyFormValues,
  formValuesFromCredential,
  keepableStoredAuth,
  switchKind,
  toCredentialPayload,
  validateAccountForm,
} from "./accountModel";
import { EndpointSection } from "./EndpointSection";
import { Field, SelectField } from "./fields";

export type AccountFormResult = ReturnType<typeof toCredentialPayload>;

type AccountFormProps = {
  /** Non-empty list from `GET /admin/credential-kinds`. */
  kinds: CredentialKindInfo[];
  /** Names of every configured credential. */
  credentialNames: string[];
  /** The credential being edited; absent when adding. */
  stored?: CredentialPayload;
  pending: boolean;
  /** Error from the last save; the form keeps its values. */
  error: unknown;
  onSubmit: (result: AccountFormResult) => void;
  onCancel: () => void;
};

const MODE_LABELS: Record<CredentialMode, string> = {
  enabled: "Enabled",
  monitor: "Monitor (usage only, never routed)",
  disabled: "Disabled",
};

export function AccountForm({
  kinds,
  credentialNames,
  stored,
  pending,
  error,
  onSubmit,
  onCancel,
}: AccountFormProps) {
  const findKind = (k: string) => kinds.find((info) => info.kind === k);
  const [values, setValues] = useState<AccountFormValues>(() =>
    stored
      ? formValuesFromCredential(stored, findKind(stored.kind))
      : emptyFormValues(kinds[0]),
  );
  const [errors, setErrors] = useState<AccountFormErrors>({});
  const kind = findKind(values.kind);
  const storedAuth = keepableStoredAuth(values, stored);

  const onChange = (patch: Partial<AccountFormValues>) =>
    setValues((v) => ({ ...v, ...patch }));

  const onKindChange = (next: string) => {
    const nextKind = findKind(next);
    if (nextKind) setValues((v) => switchKind(v, findKind(v.kind), nextKind));
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const found = validateAccountForm(values, {
      existingNames: credentialNames.filter((n) => n !== stored?.name),
      storedAuthType: storedAuth?.type,
    });
    setErrors(found);
    if (kind && Object.keys(found).length === 0) {
      onSubmit(toCredentialPayload(values, kind, stored));
    }
  };

  const kindOptions = kinds.map((k) => ({ value: k.kind, label: k.label }));
  if (!kind) {
    kindOptions.unshift({
      value: values.kind,
      label: `${values.kind} (unknown)`,
    });
  }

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
            options={kindOptions}
            onChange={onKindChange}
          />
          <SelectField
            label="Mode"
            value={values.mode}
            options={CREDENTIAL_MODES.map((m) => ({
              value: m,
              label: MODE_LABELS[m],
            }))}
            onChange={(mode) => onChange({ mode: mode as CredentialMode })}
          />
        </div>
      </fieldset>
      {kind ? (
        <>
          <AuthSection
            values={values}
            kind={kind}
            errors={errors}
            onChange={onChange}
            storedAuth={storedAuth}
          />
          <EndpointSection
            values={values}
            kind={kind}
            errors={errors}
            onChange={onChange}
          />
        </>
      ) : (
        <ErrorBanner
          title="Unknown kind"
          error={`Kind '${values.kind}' is unknown to this proxy. Pick a supported kind to edit this credential; saving is disabled until then.`}
        />
      )}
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
        <Button type="submit" disabled={pending || !kind}>
          {pending ? "Saving…" : "Save"}
        </Button>
      </DialogFooter>
    </form>
  );
}
