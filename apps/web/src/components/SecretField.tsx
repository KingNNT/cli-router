import { Copy, Eye, EyeOff } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";

const MASK = "••••••••";

type SecretFieldProps = {
  value: string;
  /** Accessible name of the secret, e.g. "secret for main-anthropic". */
  label: string;
};

/**
 * A stored secret, masked by default. The value only enters the DOM after
 * "Reveal"; "Copy" works without revealing it.
 */
export function SecretField({ value, label }: SecretFieldProps) {
  const [revealed, setRevealed] = useState(false);
  return (
    <span className="inline-flex min-w-0 items-center gap-1">
      <code className="truncate font-mono text-xs">
        {revealed ? value : MASK}
      </code>
      <Button
        type="button"
        size="icon-xs"
        variant="ghost"
        aria-label={`${revealed ? "Hide" : "Reveal"} ${label}`}
        onClick={() => setRevealed((r) => !r)}
      >
        {revealed ? <EyeOff aria-hidden /> : <Eye aria-hidden />}
      </Button>
      <Button
        type="button"
        size="icon-xs"
        variant="ghost"
        aria-label={`Copy ${label}`}
        onClick={() => void navigator.clipboard?.writeText(value)}
      >
        <Copy aria-hidden />
      </Button>
    </span>
  );
}
