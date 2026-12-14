import { X } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";

/** A chip with a remove button, e.g. one fallback provider. */
export function RemovableBadge({
  label,
  removeLabel,
  onRemove,
}: {
  label: string;
  removeLabel: string;
  onRemove: () => void;
}) {
  return (
    <Badge variant="secondary" className="gap-1 pr-0.5">
      {label}
      <Button
        variant="ghost"
        size="icon"
        className="size-4 rounded-full"
        aria-label={removeLabel}
        onClick={onRemove}
      >
        <X className="size-3" aria-hidden />
      </Button>
    </Badge>
  );
}
