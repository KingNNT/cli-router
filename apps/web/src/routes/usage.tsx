import { ArrowDown, ArrowUp, BarChart3, RefreshCw } from "lucide-react";
import { useMemo, useState } from "react";
import {
  Bar,
  BarChart,
  CartesianGrid,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import { useUsageSummary } from "@/api/queries";
import type { components } from "@/api/schema";
import { ErrorBanner } from "@/components/ErrorBanner";
import { ListEmpty } from "@/components/ListEmpty";
import { PageHeader } from "@/components/PageHeader";
import { PageSkeleton } from "@/components/PageSkeleton";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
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

type Summary = components["schemas"]["UsageSummaryResponse"];
type ModelRow = Summary["models"][number];
type DailyRow = Summary["daily"][number];

const RANGES = ["Today", "7 days", "30 days", "All"] as const;
type Range = (typeof RANGES)[number];

/** Window `[from, to]` in epoch ms; `to` is the end of the local day. */
function rangeWindow(range: Range): { from: number; to: number } {
  const start = new Date();
  start.setHours(0, 0, 0, 0);
  const end = new Date(start);
  end.setDate(end.getDate() + 1);
  const to = end.getTime() - 1;
  switch (range) {
    case "Today":
      return { from: start.getTime(), to };
    case "7 days":
      start.setDate(start.getDate() - 6);
      return { from: start.getTime(), to };
    case "30 days":
      start.setDate(start.getDate() - 29);
      return { from: start.getTime(), to };
    case "All":
      return { from: 0, to };
  }
}

const totalTokens = (m: {
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_creation_tokens: number;
}) =>
  m.input_tokens +
  m.output_tokens +
  m.cache_read_tokens +
  m.cache_creation_tokens;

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

function DailyChart({ daily }: { daily: DailyRow[] }) {
  return (
    <div data-testid="daily-chart" className="h-64 w-full">
      <ResponsiveContainer
        width="100%"
        height="100%"
        initialDimension={{ width: 640, height: 256 }}
      >
        <BarChart data={daily}>
          <CartesianGrid vertical={false} strokeOpacity={0.3} />
          <XAxis dataKey="date" tickLine={false} fontSize={12} />
          <YAxis
            tickLine={false}
            axisLine={false}
            fontSize={12}
            width={56}
            tickFormatter={(v: number) => formatCost(v)}
          />
          <Tooltip
            formatter={(v) => formatCost(Number(v))}
            labelFormatter={(d) => String(d)}
          />
          <Bar
            dataKey="cost_usd"
            name="Cost"
            fill="var(--primary)"
            radius={[4, 4, 0, 0]}
          />
        </BarChart>
      </ResponsiveContainer>
    </div>
  );
}

type SortKey = "cost" | "tokens";

function SortHead({
  label,
  active,
  desc,
  onClick,
}: {
  label: string;
  active: boolean;
  desc: boolean;
  onClick: () => void;
}) {
  const Icon = desc ? ArrowDown : ArrowUp;
  return (
    <TableHead
      className="text-right"
      aria-sort={active ? (desc ? "descending" : "ascending") : "none"}
    >
      <Button variant="ghost" size="sm" onClick={onClick}>
        {label}
        {active && <Icon aria-hidden />}
      </Button>
    </TableHead>
  );
}

function ModelTable({ models }: { models: ModelRow[] }) {
  const [sort, setSort] = useState<{ key: SortKey; desc: boolean }>({
    key: "cost",
    desc: true,
  });
  const rows = useMemo(() => {
    const value = (m: ModelRow) =>
      sort.key === "cost" ? m.cost_usd : totalTokens(m);
    return [...models].sort((a, b) =>
      sort.desc ? value(b) - value(a) : value(a) - value(b),
    );
  }, [models, sort]);
  const toggle = (key: SortKey) =>
    setSort((s) => ({ key, desc: s.key === key ? !s.desc : true }));

  return (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>Model</TableHead>
          <TableHead>Provider</TableHead>
          <TableHead className="text-right">Requests</TableHead>
          <TableHead className="text-right">Input</TableHead>
          <TableHead className="text-right">Output</TableHead>
          <TableHead className="text-right">Cache read</TableHead>
          <TableHead className="text-right">Cache write</TableHead>
          <SortHead
            label="Tokens"
            active={sort.key === "tokens"}
            desc={sort.desc}
            onClick={() => toggle("tokens")}
          />
          <SortHead
            label="Cost"
            active={sort.key === "cost"}
            desc={sort.desc}
            onClick={() => toggle("cost")}
          />
        </TableRow>
      </TableHeader>
      <TableBody>
        {rows.map((m) => (
          <TableRow key={`${m.provider}/${m.model}`}>
            <TableCell className="font-mono text-xs">{m.model}</TableCell>
            <TableCell>{m.provider}</TableCell>
            <TableCell className="text-right tabular-nums">
              {formatNumber(m.requests)}
            </TableCell>
            <TableCell className="text-right tabular-nums">
              {formatCompact(m.input_tokens)}
            </TableCell>
            <TableCell className="text-right tabular-nums">
              {formatCompact(m.output_tokens)}
            </TableCell>
            <TableCell className="text-right tabular-nums">
              {formatCompact(m.cache_read_tokens)}
            </TableCell>
            <TableCell className="text-right tabular-nums">
              {formatCompact(m.cache_creation_tokens)}
            </TableCell>
            <TableCell className="text-right tabular-nums">
              {formatCompact(totalTokens(m))}
            </TableCell>
            <TableCell className="text-right tabular-nums">
              {formatCost(m.cost_usd)}
            </TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  );
}

export function UsageScreen() {
  const [range, setRange] = useState<Range>("Today");
  const { from, to } = useMemo(() => rangeWindow(range), [range]);
  const { data, error, isPending, isFetching, refetch } = useUsageSummary(
    from,
    to,
  );

  const totals = useMemo(() => {
    const t = { requests: 0, tokens: 0, cost: 0 };
    for (const d of data?.daily ?? []) {
      t.requests += d.requests;
      t.tokens += totalTokens(d);
      t.cost += d.cost_usd;
    }
    return t;
  }, [data]);

  return (
    <div className="space-y-6">
      <PageHeader
        title="Usage"
        description="Requests, tokens and estimated cost served by this proxy."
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

      {data && data.daily.length === 0 && data.models.length === 0 && (
        <ListEmpty
          icon={BarChart3}
          title="No usage in this range."
          description="Pick a longer range, or send some requests through the proxy."
        />
      )}

      {data && (data.daily.length > 0 || data.models.length > 0) && (
        <>
          <section className="grid gap-4 sm:grid-cols-3">
            <Stat label="Requests" value={formatNumber(totals.requests)} />
            <Stat label="Tokens" value={formatCompact(totals.tokens)} />
            <Stat label="Cost" value={formatCost(totals.cost)} />
          </section>
          <Card size="sm">
            <CardHeader>
              <CardTitle>Daily cost</CardTitle>
            </CardHeader>
            <CardContent>
              <DailyChart daily={data.daily} />
            </CardContent>
          </Card>
          <Card className="py-0">
            <ModelTable models={data.models} />
          </Card>
        </>
      )}
    </div>
  );
}
