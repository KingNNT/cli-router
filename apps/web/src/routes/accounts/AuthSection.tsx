import { Eye, EyeOff } from "lucide-react";
import { useState } from "react";
import { SecretField } from "@/components/SecretField";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  type AuthPayload,
  OAUTH_AUTH_TYPES,
  SECRET_AUTH_TYPES,
} from "./accountModel";
import { Field, type SectionProps, SelectField } from "./fields";

const AUTH_LABELS: Record<string, string> = {
  passthrough: "Passthrough (client's own credentials)",
  api_key: "API key (x-api-key)",
  bearer: "Bearer token",
  anthropic_oauth: "Anthropic OAuth",
  openai_oauth: "OpenAI OAuth",
  codex_auto: "Codex CLI login (~/.codex/auth.json)",
};

type AuthSectionProps = SectionProps & {
  /** Auth currently stored on the credential being edited. */
  storedAuth?: AuthPayload;
};

export function AuthSection({
  values,
  kind,
  errors,
  onChange,
  storedAuth,
}: AuthSectionProps) {
  const [showTyped, setShowTyped] = useState(false);
  const sameAsStored = storedAuth?.type === values.authType;
  const options = kind.auth_types.map((t) => ({
    value: t,
    label: AUTH_LABELS[t] ?? t,
  }));

  return (
    <fieldset className="grid gap-3">
      <legend className="mb-1 font-medium">Authentication</legend>
      <SelectField
        label="Auth type"
        value={values.authType}
        options={options}
        onChange={(authType) => onChange({ authType, secret: "" })}
      />
      {SECRET_AUTH_TYPES.includes(values.authType) && (
        <Field
          label={values.authType === "api_key" ? "API key" : "Token"}
          error={errors.secret}
          hint={
            sameAsStored && storedAuth && "value" in storedAuth ? (
              <span className="inline-flex items-center gap-1">
                Leave blank to keep the stored value:
                <SecretField value={storedAuth.value} label="stored secret" />
              </span>
            ) : undefined
          }
        >
          {(id, describedBy) => (
            <div className="flex gap-1">
              <Input
                id={id}
                type={showTyped ? "text" : "password"}
                autoComplete="off"
                placeholder={sameAsStored ? "Unchanged" : undefined}
                aria-describedby={describedBy}
                aria-invalid={errors.secret ? true : undefined}
                value={values.secret}
                onChange={(e) => onChange({ secret: e.target.value })}
              />
              <Button
                type="button"
                size="icon"
                variant="ghost"
                aria-label={showTyped ? "Hide typed value" : "Show typed value"}
                onClick={() => setShowTyped((s) => !s)}
              >
                {showTyped ? <EyeOff aria-hidden /> : <Eye aria-hidden />}
              </Button>
            </div>
          )}
        </Field>
      )}
      {OAUTH_AUTH_TYPES.includes(values.authType) && (
        <p className="text-muted-foreground text-xs">
          {sameAsStored
            ? "Stored tokens are kept. Use Sign in to replace them."
            : "Save, then use Sign in to fetch tokens."}
        </p>
      )}
    </fieldset>
  );
}
