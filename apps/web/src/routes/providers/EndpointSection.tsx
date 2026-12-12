import { Input } from "@/components/ui/input";
import { CheckboxField, Field, type SectionProps, SelectField } from "./fields";
import { FORMAT_MODES } from "./providerModel";

const FORMAT_MODE_LABELS: Record<(typeof FORMAT_MODES)[number], string> = {
  both: "Both (follow the client's format)",
  anthropic: "Anthropic only (translate OpenAI clients)",
  openai: "OpenAI only (translate Anthropic clients)",
};

export function EndpointSection({
  values,
  kind,
  errors,
  onChange,
}: SectionProps) {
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
      <Field
        label="Model formats"
        error={errors.modelFormats}
        hint="glob=format pairs, comma-separated; format is anthropic, openai or responses. First match wins."
      >
        {(id, describedBy) => (
          <Input
            id={id}
            className="font-mono"
            value={values.modelFormats}
            placeholder="claude-*=anthropic,gpt-*=responses"
            aria-describedby={describedBy}
            aria-invalid={errors.modelFormats ? true : undefined}
            onChange={(e) => onChange({ modelFormats: e.target.value })}
          />
        )}
      </Field>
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
