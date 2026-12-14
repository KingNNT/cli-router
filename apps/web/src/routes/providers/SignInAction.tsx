import { LogIn } from "lucide-react";
import { type ComponentType, useState } from "react";
import { Button } from "@/components/ui/button";
import { MuseLoginDialog } from "./MuseLoginDialog";
import {
  AnthropicOAuthDialog,
  type LoginDialogProps,
  OpenAiOAuthDialog,
} from "./OAuthDialog";
import type { ProviderPayload } from "./providerModel";

type SignInActionProps = {
  provider: ProviderPayload;
  /** `ProviderKindInfo.login_flow`: `anthropic_oauth`, `openai_oauth` or `muse_device`. */
  loginFlow: string;
};

/** The auth type each flow stores on the provider when it succeeds. */
const STORED_AUTH: Record<string, string> = {
  anthropic_oauth: "anthropic_oauth",
  openai_oauth: "openai_oauth",
  muse_device: "bearer",
};

const AUTH_NAMES: Record<string, string> = {
  api_key: "API key",
  bearer: "bearer token",
  anthropic_oauth: "Anthropic OAuth",
  openai_oauth: "OpenAI OAuth",
  codex_auto: "Codex CLI login",
};

/**
 * Name of the credentials a successful sign-in overwrites, or undefined when
 * it stores the same type or the provider holds none (passthrough).
 */
function replacedAuth(provider: ProviderPayload, loginFlow: string) {
  const current = provider.auth?.type ?? "passthrough";
  if (current === "passthrough" || current === STORED_AUTH[loginFlow]) {
    return undefined;
  }
  return AUTH_NAMES[current] ?? current;
}

const dialogs: Record<string, ComponentType<LoginDialogProps>> = {
  anthropic_oauth: AnthropicOAuthDialog,
  openai_oauth: OpenAiOAuthDialog,
  muse_device: MuseLoginDialog,
};

/** "Sign in" row action; opens the dialog for the kind's `login_flow`. */
export function SignInAction({ provider, loginFlow }: SignInActionProps) {
  const [open, setOpen] = useState(false);
  const LoginDialog = dialogs[loginFlow];
  if (!LoginDialog) return null;
  return (
    <>
      <Button size="sm" variant="ghost" onClick={() => setOpen(true)}>
        <LogIn aria-hidden />
        <span className="sr-only">Sign in {provider.name}</span>
      </Button>
      {open && (
        <LoginDialog
          providerName={provider.name}
          replacesAuth={replacedAuth(provider, loginFlow)}
          onClose={() => setOpen(false)}
        />
      )}
    </>
  );
}
