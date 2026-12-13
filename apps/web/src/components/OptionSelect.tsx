import { cn } from "cn";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

export type Option = { value: string; label: string };

/** Radix Select can't use "" as an item value; this stands in for it. */
const EMPTY = "__empty__";

type OptionSelectProps = {
  value: string;
  options: readonly Option[];
  onChange: (value: string) => void;
  /** Accessible name when there is no visible `<Label htmlFor>`. */
  label?: string;
  id?: string;
  describedBy?: string;
  placeholder?: string;
  disabled?: boolean;
  size?: "sm" | "default";
  className?: string;
};

/** A shadcn Select over a flat list of value/label options. */
export function OptionSelect({
  value,
  options,
  onChange,
  label,
  id,
  describedBy,
  placeholder,
  disabled,
  size,
  className,
}: OptionSelectProps) {
  const encode = (v: string) => (v === "" ? EMPTY : v);
  // With no "" option, an empty value means "nothing chosen": show the
  // placeholder rather than a phantom selection.
  const hasEmpty = options.some((o) => o.value === "");
  return (
    <Select
      value={value === "" && !hasEmpty ? "" : encode(value)}
      onValueChange={(v) => onChange(v === EMPTY ? "" : v)}
      disabled={disabled}
    >
      <SelectTrigger
        id={id}
        aria-label={label}
        aria-describedby={describedBy}
        size={size}
        className={cn("w-full", className)}
      >
        <SelectValue placeholder={placeholder} />
      </SelectTrigger>
      <SelectContent>
        {options.map((o) => (
          <SelectItem key={o.value} value={encode(o.value)}>
            {o.label}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}
