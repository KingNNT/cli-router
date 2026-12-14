import {
  NativeSelect,
  NativeSelectOption,
} from "@/components/ui/native-select";

type ProviderSelectProps = {
  label: string;
  value: string;
  /** Names of the providers that exist. */
  providers: readonly string[];
  onChange: (value: string) => void;
};

/** Lists only existing providers; a stale value stays visible so it isn't silently changed. */
export function ProviderSelect({
  label,
  value,
  providers,
  onChange,
}: ProviderSelectProps) {
  return (
    <NativeSelect
      aria-label={label}
      className="w-full"
      value={value}
      onChange={(e) => onChange(e.target.value)}
    >
      {value === "" && (
        <NativeSelectOption value="">Select provider…</NativeSelectOption>
      )}
      {value !== "" && !providers.includes(value) && (
        <NativeSelectOption value={value}>
          {value} (not configured)
        </NativeSelectOption>
      )}
      {providers.map((name) => (
        <NativeSelectOption key={name} value={name}>
          {name}
        </NativeSelectOption>
      ))}
    </NativeSelect>
  );
}
