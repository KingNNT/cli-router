import { useState } from "react";

type MutationLike = { isPending: boolean; reset: () => void };

/**
 * Local unsaved state for a config section: `local ?? server`, a dirty flag
 * and the edit / discard / saved transitions shared by the section screens.
 * `serialize` makes two drafts comparable.
 */
export function useSectionDraft<T>(
  server: T | null,
  serialize: (draft: T) => string,
  mutation: MutationLike,
) {
  const [local, setLocal] = useState<T | null>(null);
  const [showErrors, setShowErrors] = useState(false);

  const draft = local ?? server;
  const dirty =
    draft !== null && server !== null && serialize(draft) !== serialize(server);

  // Resetting mid-save would drop the mutate-level onSuccess callback.
  const clearError = () => {
    if (!mutation.isPending) mutation.reset();
  };

  return {
    draft,
    dirty,
    showErrors,
    /** Replace the draft (user edit). */
    edit: (next: T) => {
      clearError();
      setLocal(next);
    },
    /** Throw the edits away and show the server's values again. */
    discard: () => {
      clearError();
      setLocal(null);
      setShowErrors(false);
    },
    /** Start revealing validation messages (on Save click). */
    revealErrors: () => setShowErrors(true),
    /** Save succeeded: drop the draft unless it changed while saving. */
    saved: (sent: T) => {
      setLocal((current) =>
        current !== null && serialize(current) === serialize(sent)
          ? null
          : current,
      );
      setShowErrors(false);
    },
  };
}
