import {
  CheckboxField,
  plainOptions,
  type SectionProps,
  SelectField,
} from "./fields";
import { THINKING_MODES } from "./providerModel";

const THINKING_MODE_LABELS: Record<(typeof THINKING_MODES)[number], string> = {
  split_only: "Split only (keep reasoning for the client)",
  strip_all: "Strip all thinking",
};

export function ThinkingSection({ values, kind, onChange }: SectionProps) {
  const levels = ["unset", ...kind.thinking_levels];
  // Keep a stored level the kind no longer offers visible rather than
  // silently replacing it.
  if (!levels.includes(values.thinkingLevel)) levels.push(values.thinkingLevel);

  return (
    <fieldset className="grid gap-3">
      <legend className="mb-1 font-medium">Thinking</legend>
      <SelectField
        label="Thinking level"
        value={values.thinkingLevel}
        options={plainOptions(levels)}
        onChange={(thinkingLevel) => onChange({ thinkingLevel })}
      />
      <CheckboxField
        label="Override the client's thinking setting"
        checked={values.thinkingForce}
        onChange={(thinkingForce) => onChange({ thinkingForce })}
      />
      {kind.supports_thinking_mode && (
        <SelectField
          label="Thinking mode"
          value={values.thinkingMode}
          options={THINKING_MODES.map((m) => ({
            value: m,
            label: THINKING_MODE_LABELS[m],
          }))}
          onChange={(thinkingMode) => onChange({ thinkingMode })}
        />
      )}
    </fieldset>
  );
}
