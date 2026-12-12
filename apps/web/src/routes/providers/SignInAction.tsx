import type { ProviderPayload } from "./providerModel";

type SignInActionProps = {
  provider: ProviderPayload;
  /** `ProviderKindInfo.login_flow`: `anthropic_oauth`, `openai_oauth` or `muse_device`. */
  loginFlow: string;
};

/**
 * Row action slot for the kind's interactive sign-in. Rendered only for kinds
 * with a `login_flow`; the OAuth / Muse device dialogs land here in a later task.
 */
export function SignInAction(_props: SignInActionProps) {
  return null;
}
