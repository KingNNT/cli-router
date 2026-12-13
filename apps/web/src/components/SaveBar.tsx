import { Button } from "@/components/ui/button";

type SaveBarProps = {
  dirty: boolean;
  pending: boolean;
  /** Blocks Save without hiding the bar, e.g. while data it needs is loading. */
  saveDisabled?: boolean;
  onSave: () => void;
  onDiscard: () => void;
};

/**
 * Save / Discard for a whole section, pinned to the bottom of the viewport.
 * Rendered only while there are unsaved changes (or a save is in flight).
 */
export function SaveBar({
  dirty,
  pending,
  saveDisabled = false,
  onSave,
  onDiscard,
}: SaveBarProps) {
  if (!dirty && !pending) return null;
  return (
    <>
      {/* Keeps the last form field clear of the bar. */}
      <div aria-hidden className="h-16" />
      <section
        aria-label="Unsaved changes"
        className="fixed inset-x-0 bottom-4 z-20 mx-auto flex w-fit items-center gap-3 rounded-xl border bg-popover px-4 py-2 text-popover-foreground shadow-lg"
      >
        <span className="text-sm">Unsaved changes</span>
        <Button
          variant="ghost"
          size="sm"
          disabled={pending}
          onClick={onDiscard}
        >
          Discard
        </Button>
        <Button size="sm" disabled={pending || saveDisabled} onClick={onSave}>
          {pending ? "Saving…" : "Save"}
        </Button>
      </section>
    </>
  );
}
