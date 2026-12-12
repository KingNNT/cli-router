import { Check, Copy, X } from "lucide-react";
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";

const COPIED_MS = 1_500;

type CopyButtonProps = {
  value: string;
  /** Accessible name, e.g. "Copy code". */
  label: string;
};

export type CopyStatus = "idle" | "copied" | "failed";

/**
 * Clipboard copy with a short-lived status: "copied", or "failed" when the
 * clipboard is missing or refuses (e.g. an insecure origin).
 */
export function useCopy(value: string) {
  const [status, setStatus] = useState<CopyStatus>("idle");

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

  return { status, copy };
}

export const copyStatusText = (status: CopyStatus) =>
  status === "copied" ? "Copied" : status === "failed" ? "Copy failed" : "Copy";

export function CopyStatusIcon({ status }: { status: CopyStatus }) {
  return status === "copied" ? (
    <Check aria-hidden />
  ) : status === "failed" ? (
    <X aria-hidden />
  ) : (
    <Copy aria-hidden />
  );
}

/** Copies `value` to the clipboard and briefly shows "Copied" or "Copy failed". */
export function CopyButton({ value, label }: CopyButtonProps) {
  const { status, copy } = useCopy(value);
  return (
    <Button
      type="button"
      size="sm"
      variant="outline"
      aria-label={label}
      onClick={() => void copy()}
    >
      <CopyStatusIcon status={status} />
      {copyStatusText(status)}
    </Button>
  );
}
