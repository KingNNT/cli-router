import { Input } from "@/components/ui/input";
import { FORMAT_MODES, THINKING_MODES } from "./accountModel";
import { CheckboxField, Field, type SectionProps, SelectField } from "./fields";

const FORMAT_MODE_LABELS: Record<(typeof FORMAT_MODES)[number], string> = {
  both: "Both (follow the client's format)",
  anthropic: "Anthropic only (translate OpenAI clients)",
  openai: "OpenAI only (translate Anthropic clients)",
};

const THINKING_MODE_LABELS: Record<(typeof THINKING_MODES)[number], string> = {
  split_only: "Split only (keep reasoning for the client)",
  strip_all: "Strip all thinking",
};

export function EndpointSection({ values, kind, onChange }: SectionProps) {
  return (
    <fieldset className="grid gap-3">
      <legend className="mb-1 font-medium">Endpoints</legend>
      <Field label="Anthropic base URL">
        {(id) => (
          <Input
            id={id}
            value={values.anthropicBaseUrl}
            placeholder={kind.default_anthropic_base_url ?? "Not used"}
            onChange={(e) => onChange({ anthropicBaseUrl: e.target.value })}
          />
        )}
      </Field>
      <Field label="OpenAI base URL">
        {(id) => (
          <Input
            id={id}
            value={values.openaiBaseUrl}
            placeholder={kind.default_openai_base_url ?? "Not used"}
            onChange={(e) => onChange({ openaiBaseUrl: e.target.value })}
          />
        )}
      </Field>
      {kind.supports_format_mode && (
        <SelectField
          label="Format mode"
          value={values.formatMode}
          options={FORMAT_MODES.map((m) => ({
            value: m,
            label: FORMAT_MODE_LABELS[m],
          }))}
          onChange={(formatMode) => onChange({ formatMode })}
        />
      )}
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
      {kind.supports_sanitize_empty_tools && (
        <CheckboxField
          label="Drop empty tools arrays"
          checked={values.sanitizeEmptyTools}
          onChange={(sanitizeEmptyTools) => onChange({ sanitizeEmptyTools })}
        />
      )}
    </fieldset>
  );
}
