import { Check, Copy, X } from "lucide-react";
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";

const COPIED_MS = 1_500;

type CopyButtonProps = {
  value: string;
  /** Accessible name, e.g. "Copy code". */
  label: string;
};

/**
 * Copies `value` to the clipboard and briefly shows "Copied", or "Copy failed"
 * when the clipboard is missing or refuses (e.g. an insecure origin).
 */
export function CopyButton({ value, label }: CopyButtonProps) {
  const [status, setStatus] = useState<"idle" | "copied" | "failed">("idle");

  useEffect(() => {
    if (status === "idle") return;
    const timer = setTimeout(() => setStatus("idle"), COPIED_MS);
    return () => clearTimeout(timer);
  }, [status]);

  const copy = async () => {
    try {
      if (!navigator.clipboard) throw new Error("clipboard unavailable");
      await navigator.clipboard.writeText(value);
      setStatus("copied");
    } catch {
      setStatus("failed");
    }
  };

  return (
    <Button
      type="button"
      size="sm"
      variant="outline"
      aria-label={label}
      onClick={() => void copy()}
    >
      {status === "copied" ? (
        <Check aria-hidden />
      ) : status === "failed" ? (
        <X aria-hidden />
      ) : (
        <Copy aria-hidden />
      )}
      {status === "copied"
        ? "Copied"
        : status === "failed"
          ? "Copy failed"
          : "Copy"}
    </Button>
  );
}
