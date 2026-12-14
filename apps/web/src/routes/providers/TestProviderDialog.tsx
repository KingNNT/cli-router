import { type FormEvent, useState } from "react";
import { useTestProvider } from "@/api/queries";
import type { components } from "@/api/schema";
import { ErrorBanner } from "@/components/ErrorBanner";
import { Badge } from "@/components/ui/badge";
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

export type TestProviderResponse =
  components["schemas"]["TestProviderResponse"];

type TestProviderDialogProps = {
  providerName: string;
  suggestedModel: string | null | undefined;
  onOpenChange: (open: boolean) => void;
  onResult: (result: TestProviderResponse) => void;
};

/** One-shot connectivity test against a provider. Mounted only while open. */
export function TestProviderDialog({
  providerName,
  suggestedModel,
  onOpenChange,
  onResult,
}: TestProviderDialogProps) {
  const [model, setModel] = useState(suggestedModel ?? "");
  const test = useTestProvider();

  const run = (e: FormEvent) => {
    e.preventDefault();
    test.mutate(
      { name: providerName, model: model.trim() },
      { onSuccess: onResult },
    );
  };

  return (
    <Dialog open onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>Test {providerName}</DialogTitle>
          <DialogDescription>
            Sends one small request through this provider.
          </DialogDescription>
        </DialogHeader>
        <form className="flex items-end gap-2" onSubmit={run}>
          <div className="grid flex-1 gap-1.5">
            <Label htmlFor="test-model">Model</Label>
            <Input
              id="test-model"
              value={model}
              onChange={(e) => setModel(e.target.value)}
            />
          </div>
          <Button type="submit" disabled={test.isPending || !model.trim()}>
            {test.isPending ? "Testing…" : "Run test"}
          </Button>
        </form>
        {test.isError && <ErrorBanner error={test.error} title="Test failed" />}
        {test.data && <TestResult result={test.data} />}
      </DialogContent>
    </Dialog>
  );
}

function TestResult({ result }: { result: TestProviderResponse }) {
  return (
    <div className="grid gap-2">
      <div className="flex flex-wrap items-center gap-2">
        <Badge variant={result.success ? "secondary" : "destructive"}>
          {result.success ? "OK" : "Failed"}
        </Badge>
        <span className="tabular-nums">{result.latency_ms} ms</span>
        {result.status_code != null && (
          <span className="text-muted-foreground">
            HTTP {result.status_code}
          </span>
        )}
      </div>
      {result.error && (
        <pre className="max-h-60 overflow-auto whitespace-pre-wrap break-all rounded-md bg-muted p-2 font-mono text-xs">
          {result.error}
        </pre>
      )}
    </div>
  );
}

/** Short summary for the providers table, e.g. "OK · 120 ms". */
export function testSummary(result: TestProviderResponse): string {
  return `${result.success ? "OK" : "Failed"} · ${result.latency_ms} ms`;
}
