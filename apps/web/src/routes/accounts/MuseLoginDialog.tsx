import { useEffect, useRef, useState } from "react";
import { loginFailure, useCompleteLogin } from "@/api/queries";
import { CopyButton } from "@/components/CopyButton";
import { ErrorBanner } from "@/components/ErrorBanner";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  type LoginDialogProps,
  ReplacesAuthNote,
  useStartOnOpen,
} from "./OAuthDialog";

/** How often to ask the server whether the device code was approved. */
export const MUSE_POLL_MS = 5_000;

/**
 * Meta Muse Code device login: the user enters `user_code` on the
 * verification page; meanwhile `complete` is polled (each call checks Meta
 * once and answers `pending` until approved). Polling stops on success,
 * failure, "Stop checking" or when the dialog closes.
 */
export function MuseLoginDialog({
  credentialName,
  replacesAuth,
  onClose,
}: LoginDialogProps) {
  // `delay` before the next check; a new object re-arms the poll loop.
  const [poll, setPoll] = useState<{ delay: number } | null>(null);
  const complete = useCompleteLogin("muse");
  const { start, restart } = useStartOnOpen("muse", credentialName, () =>
    setPoll({ delay: MUSE_POLL_MS }),
  );
  const session = start.data;
  const failure = loginFailure(complete);

  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const checkOnce = complete.mutateAsync;

  useEffect(() => {
    if (!poll || !session) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const check = async () => {
      try {
        const result = await checkOnce({
          state_id: session.state_id,
          code: "",
          credential_name: credentialName,
        });
        // Success closes via the effect below, even after Stop.
        if (cancelled || result.success) return;
        if (result.pending) timer = setTimeout(check, MUSE_POLL_MS);
        else setPoll(null);
      } catch {
        if (!cancelled) setPoll(null);
      }
    };
    timer = setTimeout(check, poll.delay);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [poll, session, credentialName, checkOnce]);

  // An approval closes the dialog even if it lands after "Stop checking".
  useEffect(() => {
    if (complete.data?.success) onCloseRef.current();
  }, [complete.data]);

  const startOver = () => {
    complete.reset();
    setPoll(null);
    restart();
  };

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>Sign in {credentialName}</DialogTitle>
          <DialogDescription>
            Approve this proxy with your Meta account. The minted API key is
            stored on this credential.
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
          <div className="grid gap-3 text-sm">
            <p>
              Open{" "}
              <a
                className="break-all underline"
                href={session.authorization_url}
                target="_blank"
                rel="noopener noreferrer"
              >
                {session.authorization_url}
              </a>{" "}
              and enter this code:
            </p>
            {session.user_code && (
              <div className="flex items-center gap-2">
                <code className="rounded-md bg-muted px-3 py-1.5 font-mono text-lg tracking-widest">
                  {session.user_code}
                </code>
                <CopyButton value={session.user_code} label="Copy code" />
              </div>
            )}
            {failure != null ? (
              <>
                <ErrorBanner error={failure} title="Sign-in failed" />
                <div className="flex justify-end">
                  <Button variant="outline" onClick={startOver}>
                    Start over
                  </Button>
                </div>
              </>
            ) : poll ? (
              <div className="flex items-center justify-between gap-2">
                <span className="text-muted-foreground">
                  Waiting for approval…
                </span>
                <Button variant="outline" onClick={() => setPoll(null)}>
                  Stop checking
                </Button>
              </div>
            ) : (
              <div className="flex items-center justify-between gap-2">
                <span className="text-muted-foreground">
                  Not checking for approval.
                </span>
                {/* One check at a time: a second request on the same
                    state_id could race the first and lose an approval. */}
                <Button
                  disabled={complete.isPending}
                  onClick={() => setPoll({ delay: 0 })}
                >
                  Check again
                </Button>
              </div>
            )}
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}
