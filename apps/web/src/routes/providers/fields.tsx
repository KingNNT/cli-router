import { type ReactNode, useId } from "react";
import { OptionSelect } from "@/components/OptionSelect";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import type {
  ProviderFormErrors,
  ProviderFormValues,
  ProviderKindInfo,
} from "./providerModel";

/** Props every form section receives. */
export type SectionProps = {
  values: ProviderFormValues;
  kind: ProviderKindInfo;
  errors: ProviderFormErrors;
  onChange: (patch: Partial<ProviderFormValues>) => void;
};

type FieldProps = {
  label: string;
  hint?: ReactNode;
  error?: string;
  children: (id: string, describedBy: string | undefined) => ReactNode;
};

/** Label + control + hint/error, wired up for accessibility. */
export function Field({ label, hint, error, children }: FieldProps) {
  const id = useId();
  const noteId = `${id}-note`;
  const note = error ?? hint;
  return (
    <div className="grid gap-1.5">
      <Label htmlFor={id}>{label}</Label>
      {children(id, note ? noteId : undefined)}
      {note && (
        <p
          id={noteId}
          className={
            error ? "text-destructive text-xs" : "text-muted-foreground text-xs"
          }
        >
          {note}
        </p>
      )}
    </div>
  );
}

type SelectFieldProps = {
  label: string;
  value: string;
  options: readonly { value: string; label: string }[];
  onChange: (value: string) => void;
  hint?: ReactNode;
};

export function SelectField({
  label,
  value,
  options,
  onChange,
  hint,
}: SelectFieldProps) {
  return (
    <Field label={label} hint={hint}>
      {(id, describedBy) => (
        <OptionSelect
          id={id}
          describedBy={describedBy}
          value={value}
          options={options}
          onChange={onChange}
        />
      )}
    </Field>
  );
}

export function CheckboxField({
  label,
  checked,
  onChange,
}: {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
}) {
  const id = useId();
  return (
    <div className="flex items-center gap-2">
      <Checkbox
        id={id}
        checked={checked}
        onCheckedChange={(c) => onChange(c === true)}
      />
      <Label htmlFor={id}>{label}</Label>
    </div>
  );
}

/** Label + Switch for an on/off setting, with an optional hint. */
export function SwitchField({
  label,
  hint,
  checked,
  onChange,
}: {
  label: string;
  hint?: ReactNode;
  checked: boolean;
  onChange: (checked: boolean) => void;
}) {
  const id = useId();
  return (
    <div className="flex items-start justify-between gap-4">
      <div className="grid gap-1">
        <Label htmlFor={id}>{label}</Label>
        {hint && <p className="text-muted-foreground text-xs">{hint}</p>}
      </div>
      <Switch id={id} checked={checked} onCheckedChange={onChange} />
    </div>
  );
}

/** `[{value, label}]` where label = value, for plain string option lists. */
export const plainOptions = (values: readonly string[]) =>
  values.map((value) => ({ value, label: value }));
