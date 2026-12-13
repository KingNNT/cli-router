import { type FormEvent, useEffect, useRef, useState } from "react";
import {
  type LoginFlow,
  loginFailure,
  useCompleteLogin,
  useStartLogin,
} from "@/api/queries";
import type { components } from "@/api/schema";
import { ErrorBanner } from "@/components/ErrorBanner";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";

type StartOAuthResponse = components["schemas"]["StartOAuthResponse"];

export type LoginDialogProps = {
  credentialName: string;
  /** Name of the stored auth a successful sign-in replaces, if any. */
  replacesAuth?: string;
  onClose: () => void;
};

/** Warns that signing in overwrites the auth of another auth type. */
export function ReplacesAuthNote({ replacesAuth }: { replacesAuth?: string }) {
  if (!replacesAuth) return null;
  return (
    <p className="text-muted-foreground text-sm">
      Signing in replaces this credential's stored {replacesAuth} auth.
    </p>
  );
}

/**
 * Calls the flow's `start` once when the dialog opens (the ref keeps
 * StrictMode's double effect from starting two logins). `restart` begins a
 * fresh login, e.g. after the server dropped the previous one.
 */
export function useStartOnOpen(
  flow: LoginFlow,
  credentialName: string,
  onStarted?: (session: StartOAuthResponse) => void,
) {
  const start = useStartLogin(flow);
  const onStartedRef = useRef(onStarted);
  onStartedRef.current = onStarted;
  const restart = () =>
    start.mutate(credentialName, {
      onSuccess: (session) => onStartedRef.current?.(session),
    });
  const started = useRef(false);
  // biome-ignore lint/correctness/useExhaustiveDependencies: start exactly once per open dialog.
  useEffect(() => {
    if (started.current) return;
    started.current = true;
    restart();
  }, []);
  return { start, restart };
}

/** Text before `#` of a pasted `code#state` (the whole value if there's no `#`). */
export function codeFromPaste(pasted: string): string {
  return pasted.trim().split("#")[0]?.trim() ?? "";
}

/**
 * Anthropic PKCE paste flow: open the authorize page, the user pastes the
 * `code#state` it shows. The server consumes the `state_id` on complete, so a
 * failed exchange needs a fresh start.
 */
export function AnthropicOAuthDialog({
  credentialName,
  replacesAuth,
  onClose,
}: LoginDialogProps) {
  const [pasted, setPasted] = useState("");
  const complete = useCompleteLogin("anthropic");
  const { start, restart } = useStartOnOpen(
    "anthropic",
    credentialName,
    (session) => window.open(session.authorization_url, "_blank", "noopener"),
  );
  const session = start.data;
  const failure = loginFailure(complete);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!session) return;
    complete.mutate(
      {
        state_id: session.state_id,
        code: codeFromPaste(pasted),
        credential_name: credentialName,
      },
      { onSuccess: (result) => result.success && onClose() },
    );
  };

  const startOver = () => {
    complete.reset();
    setPasted("");
    restart();
  };

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>Sign in {credentialName}</DialogTitle>
          <DialogDescription>
            Sign in with your Claude account to store OAuth tokens on this
            credential.
          </DialogDescription>
        </DialogHeader>
        <ReplacesAuthNote replacesAuth={replacesAuth} />
        {start.isPending && <p className="text-sm">Starting sign-in…</p>}
        {start.isError && (
          <ErrorBanner
            error={start.error}
            title="Could not start sign-in"
            onRetry={restart}
          />
        )}
        {session && (
          <form className="grid gap-3" onSubmit={submit}>
            <p className="text-sm">
              A sign-in page opened in a new tab. Approve access, then paste the
              code it shows (<code>code#state</code>).{" "}
              <a
                className="underline"
                href={session.authorization_url}
                target="_blank"
                rel="noopener noreferrer"
              >
                Open the sign-in page
              </a>
            </p>
            <div className="grid gap-1.5">
              <Label htmlFor="oauth-code">Authorization code</Label>
              <Input
                id="oauth-code"
                autoComplete="off"
                value={pasted}
                onChange={(e) => setPasted(e.target.value)}
              />
            </div>
            {failure != null && (
              <ErrorBanner error={failure} title="Sign-in failed" />
            )}
            <div className="flex justify-end gap-2">
              {failure != null && (
                <Button type="button" variant="outline" onClick={startOver}>
                  Start over
                </Button>
              )}
              <Button
                type="submit"
                disabled={complete.isPending || !codeFromPaste(pasted)}
              >
                {complete.isPending ? "Signing in…" : "Sign in"}
              </Button>
            </div>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}

/**
 * OpenAI / Codex: not a browser redirect. `start` returns an instruction
 * (run `codex login`); `complete` imports the token `codex login` cached in
 * `~/.codex/auth.json`.
 */
export function OpenAiOAuthDialog({
  credentialName,
  replacesAuth,
  onClose,
}: LoginDialogProps) {
  const complete = useCompleteLogin("openai");
  const { start, restart } = useStartOnOpen("openai", credentialName);
  const session = start.data;
  const failure = loginFailure(complete);

  const importToken = () => {
    if (!session) return;
    complete.mutate(
      { state_id: session.state_id, code: "", credential_name: credentialName },
      { onSuccess: (result) => result.success && onClose() },
    );
  };

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>Sign in {credentialName}</DialogTitle>
          <DialogDescription>
            Imports the ChatGPT token that <code>codex login</code> caches in{" "}
            <code>~/.codex/auth.json</code> on the proxy's machine.
          </DialogDescription>
        </DialogHeader>
        <ReplacesAuthNote replacesAuth={replacesAuth} />
        {start.isPending && <p className="text-sm">Checking…</p>}
        {start.isError && (
          <ErrorBanner
            error={start.error}
            title="Could not start sign-in"
            onRetry={restart}
          />
        )}
        {session && (
          <>
            <p className="rounded-md bg-muted p-2 text-sm">
              {session.authorization_url}
            </p>
            {failure != null && (
              <ErrorBanner error={failure} title="Import failed" />
            )}
            <div className="flex justify-end">
              <Button onClick={importToken} disabled={complete.isPending}>
                {complete.isPending
                  ? "Importing…"
                  : "I've run codex login — import token"}
              </Button>
            </div>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}
