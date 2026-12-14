import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";

type SaveBarProps = {
  dirty: boolean;
  pending: boolean;
  onSave: () => void;
  onDiscard: () => void;
};

/** "Unsaved changes" marker with the one Save button for a whole section. */
export function SaveBar({ dirty, pending, onSave, onDiscard }: SaveBarProps) {
  return (
    <div className="flex items-center gap-3">
      {dirty && <Badge variant="secondary">Unsaved changes</Badge>}
      <Button
        variant="outline"
        disabled={!dirty || pending}
        onClick={onDiscard}
      >
        Discard
      </Button>
      <Button disabled={!dirty || pending} onClick={onSave}>
        {pending ? "Saving…" : "Save"}
      </Button>
    </div>
  );
}
