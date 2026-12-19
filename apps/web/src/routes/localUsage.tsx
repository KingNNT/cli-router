import { Laptop, RefreshCw } from "lucide-react";
import { useMemo, useState } from "react";
import { useCollectedUsageSummary } from "@/api/queries";
import type { components } from "@/api/schema";
import { ErrorBanner } from "@/components/ErrorBanner";
import { ListEmpty } from "@/components/ListEmpty";
import { PageHeader } from "@/components/PageHeader";
import { PageSkeleton } from "@/components/PageSkeleton";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { formatCompact, formatCost, formatNumber } from "@/lib/format";

type Summary = components["schemas"]["CollectedUsageSummaryResponse"];
type Total = Summary["daily"][number];

const RANGES = ["7 days", "30 days", "90 days"] as const;
type Range = (typeof RANGES)[number];
const DAYS: Record<Range, number> = {
  "7 days": 7,
  "30 days": 30,
  "90 days": 90,
};

/** `[from, to]` in epoch ms: the last `days` local days, today included. */
function rangeWindow(range: Range): { from: number; to: number } {
  const start = new Date();
  start.setHours(0, 0, 0, 0);
  const end = new Date(start);
  end.setDate(end.getDate() + 1);
  start.setDate(start.getDate() - (DAYS[range] - 1));
  return { from: start.getTime(), to: end.getTime() - 1 };
}

const tokens = (t: Total) =>
  t.input_tokens +
  t.output_tokens +
  t.reasoning_tokens +
  t.cache_read_tokens +
  t.cache_write_tokens;

function Stat({ label, value }: { label: string; value: string }) {
  return (
    <Card size="sm">
      <CardHeader>
        <CardDescription>{label}</CardDescription>
        <CardTitle className="text-2xl tabular-nums">{value}</CardTitle>
      </CardHeader>
    </Card>
  );
}

function TotalsTable({
  title,
  keyLabel,
  rows,
}: {
  title: string;
  keyLabel: string;
  rows: Total[];
}) {
  return (
    <Card className="py-0">
      <Table aria-label={title}>
        <TableHeader>
          <TableRow>
            <TableHead>{keyLabel}</TableHead>
            <TableHead className="text-right">Messages</TableHead>
            <TableHead className="text-right">Input</TableHead>
            <TableHead className="text-right">Output</TableHead>
            <TableHead className="text-right">Cache read</TableHead>
            <TableHead className="text-right">Cache write</TableHead>
            <TableHead className="text-right">Tokens</TableHead>
            <TableHead className="text-right">Cost</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {rows.map((r) => (
            <TableRow key={r.key}>
              <TableCell className="font-mono text-xs">{r.key}</TableCell>
              <TableCell className="text-right tabular-nums">
                {formatNumber(r.messages)}
              </TableCell>
              <TableCell className="text-right tabular-nums">
                {formatCompact(r.input_tokens)}
              </TableCell>
              <TableCell className="text-right tabular-nums">
                {formatCompact(r.output_tokens + r.reasoning_tokens)}
              </TableCell>
              <TableCell className="text-right tabular-nums">
                {formatCompact(r.cache_read_tokens)}
              </TableCell>
              <TableCell className="text-right tabular-nums">
                {formatCompact(r.cache_write_tokens)}
              </TableCell>
              <TableCell className="text-right tabular-nums">
                {formatCompact(tokens(r))}
              </TableCell>
              <TableCell className="text-right tabular-nums">
                {formatCost(r.cost_usd)}
              </TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
    </Card>
  );
}

export function LocalUsageScreen() {
  const [range, setRange] = useState<Range>("30 days");
  const { from, to } = useMemo(() => rangeWindow(range), [range]);
  const { data, error, isPending, isFetching, refetch } =
    useCollectedUsageSummary(from, to);

  const totals = useMemo(() => {
    const t = { messages: 0, tokens: 0, cost: 0 };
    for (const d of data?.daily ?? []) {
      t.messages += d.messages;
      t.tokens += tokens(d);
      t.cost += d.cost_usd;
    }
    return t;
  }, [data]);
  const newestFirst = useMemo(() => [...(data?.daily ?? [])].reverse(), [data]);

  return (
    <div className="space-y-6">
      <PageHeader
        title="Local usage"
        description="Usage of OpenCode, Claude Code and Codex on your machines, sent by llm-hub-collector and priced with the hub's pricing."
        actions={
          <>
            <ToggleGroup
              type="single"
              variant="outline"
              size="sm"
              aria-label="Range"
              value={range}
              onValueChange={(r) => r && setRange(r as Range)}
            >
              {RANGES.map((r) => (
                <ToggleGroupItem key={r} value={r} aria-label={r}>
                  {r}
                </ToggleGroupItem>
              ))}
            </ToggleGroup>
            <Button
              variant="outline"
              size="icon-sm"
              onClick={() => void refetch()}
              disabled={isFetching}
              aria-label="Refresh"
            >
              <RefreshCw
                aria-hidden
                className={isFetching ? "animate-spin" : ""}
              />
            </Button>
          </>
        }
      />

      {error && <ErrorBanner error={error} onRetry={() => void refetch()} />}
      {isPending && !error && <PageSkeleton />}

      {data && data.daily.length === 0 && (
        <ListEmpty
          icon={Laptop}
          title="No collected usage in this range."
          description="Run llm-hub-collector on a machine with a key that holds usage.ingest (see docs/collector.md)."
        />
      )}

      {data && data.daily.length > 0 && (
        <>
          <section className="grid gap-4 sm:grid-cols-3">
            <Stat label="Messages" value={formatNumber(totals.messages)} />
            <Stat label="Tokens" value={formatCompact(totals.tokens)} />
            <Stat label="Cost" value={formatCost(totals.cost)} />
          </section>
          <TotalsTable title="By model" keyLabel="Model" rows={data.models} />
          <TotalsTable
            title="By machine"
            keyLabel="Machine / source"
            rows={data.machines}
          />
          <TotalsTable title="By day" keyLabel="Day" rows={newestFirst} />
        </>
      )}
    </div>
  );
}
