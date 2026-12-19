import { useId, useState } from "react";
import { RemovableBadge } from "@/components/RemovableBadge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";

export const INVOKE_PREFIX = "llm.invoke:";

const toggle = (list: string[], item: string, on: boolean) =>
  on ? [...list, item] : list.filter((x) => x !== item);

/** A labelled set of checkboxes over `options`; `value` holds the checked ones. */
export function CheckList({
  legend,
  options,
  value,
  onChange,
  empty = "None available",
}: {
  legend: string;
  options: readonly string[];
  value: string[];
  onChange: (next: string[]) => void;
  empty?: string;
}) {
  const id = useId();
  return (
    <fieldset className="space-y-2">
      <legend className="mb-2 font-medium text-sm">{legend}</legend>
      {options.length === 0 && (
        <p className="text-muted-foreground text-sm">{empty}</p>
      )}
      <div className="grid gap-2 sm:grid-cols-2">
        {options.map((option) => (
          <div key={option} className="flex items-center gap-2">
            <Checkbox
              id={`${id}-${option}`}
              checked={value.includes(option)}
              onCheckedChange={(on) =>
                onChange(toggle(value, option, on === true))
              }
            />
            <Label htmlFor={`${id}-${option}`} className="font-mono text-xs">
              {option}
            </Label>
          </div>
        ))}
      </div>
    </fieldset>
  );
}

/**
 * Permission checkboxes over `options`, plus free-text model globs that are
 * added as `llm.invoke:<glob>`.
 */
export function PermissionPicker({
  options,
  value,
  onChange,
}: {
  options: readonly string[];
  value: string[];
  onChange: (next: string[]) => void;
}) {
  const inputId = useId();
  const [glob, setGlob] = useState("");
  const extra = value.filter((p) => !options.includes(p));

  const addGlob = () => {
    const trimmed = glob.trim();
    if (!trimmed) return;
    const permission = `${INVOKE_PREFIX}${trimmed}`;
    if (!value.includes(permission)) onChange([...value, permission]);
    setGlob("");
  };

  return (
    <div className="space-y-3">
      <CheckList
        legend="Permissions"
        options={options}
        value={value}
        onChange={onChange}
      />
      <div className="space-y-2">
        <Label htmlFor={inputId}>Model glob</Label>
        <div className="flex gap-2">
          <Input
            id={inputId}
            placeholder="e.g. glm-*"
            className="font-mono"
            value={glob}
            onChange={(e) => setGlob(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                addGlob();
              }
            }}
          />
          <Button
            type="button"
            variant="outline"
            onClick={addGlob}
            disabled={!glob.trim()}
          >
            Add model
          </Button>
        </div>
        {extra.length > 0 && (
          <div className="flex flex-wrap gap-1">
            {extra.map((p) => (
              <RemovableBadge
                key={p}
                label={p}
                removeLabel={`Remove ${p}`}
                onRemove={() => onChange(value.filter((x) => x !== p))}
              />
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
