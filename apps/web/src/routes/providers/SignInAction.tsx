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
          onClose={() => setOpen(false)}
        />
      )}
    </>
  );
}
