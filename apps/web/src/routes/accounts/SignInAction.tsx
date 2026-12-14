import { LogIn } from "lucide-react";
import { type ComponentType, useState } from "react";
import { Button } from "@/components/ui/button";
import type { CredentialPayload } from "./accountModel";
import { MuseLoginDialog } from "./MuseLoginDialog";
import {
  AnthropicOAuthDialog,
  type LoginDialogProps,
  OpenAiOAuthDialog,
} from "./OAuthDialog";

type SignInActionProps = {
  credential: CredentialPayload;
  /** `CredentialKindInfo.login_flow`: `anthropic_oauth`, `openai_oauth` or `muse_device`. */
  loginFlow: string;
};

/** The auth type each flow stores on the credential when it succeeds. */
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
 * Name of the auth a successful sign-in overwrites, or undefined when
 * it stores the same type or the credential holds none (passthrough).
 */
function replacedAuth(credential: CredentialPayload, loginFlow: string) {
  const current = credential.auth?.type ?? "passthrough";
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
export function SignInAction({ credential, loginFlow }: SignInActionProps) {
  const [open, setOpen] = useState(false);
  const LoginDialog = dialogs[loginFlow];
  if (!LoginDialog) return null;
  return (
    <>
      <Button size="sm" variant="ghost" onClick={() => setOpen(true)}>
        <LogIn aria-hidden />
        <span className="sr-only">Sign in {credential.name}</span>
      </Button>
      {open && (
        <LoginDialog
          credentialName={credential.name}
          replacesAuth={replacedAuth(credential, loginFlow)}
          onClose={() => setOpen(false)}
        />
      )}
    </>
  );
}
