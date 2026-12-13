import { type FormEvent, useState } from "react";
import { useTestCredential } from "@/api/queries";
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

export type TestAccountResponse = components["schemas"]["TestProviderResponse"];

type TestAccountDialogProps = {
  credentialName: string;
  suggestedModel: string | null | undefined;
  onOpenChange: (open: boolean) => void;
  onResult: (result: TestAccountResponse) => void;
};

/** One-shot connectivity test against a credential. Mounted only while open. */
export function TestAccountDialog({
  credentialName,
  suggestedModel,
  onOpenChange,
  onResult,
}: TestAccountDialogProps) {
  const [model, setModel] = useState(suggestedModel ?? "");
  const test = useTestCredential();

  const run = (e: FormEvent) => {
    e.preventDefault();
    test.mutate(
      { name: credentialName, model: model.trim() },
      { onSuccess: onResult },
    );
  };

  return (
    <Dialog open onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>Test {credentialName}</DialogTitle>
          <DialogDescription>
            Sends one small request through this credential.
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

function TestResult({ result }: { result: TestAccountResponse }) {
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

/** Short summary for the credentials table, e.g. "OK · 120 ms". */
export function testSummary(result: TestAccountResponse): string {
  return `${result.success ? "OK" : "Failed"} · ${result.latency_ms} ms`;
}
