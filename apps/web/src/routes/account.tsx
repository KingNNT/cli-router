import { RefreshCw, UserRound } from "lucide-react";
import {
  ACCOUNT_REFRESH_MS,
  useAccountUsage,
  useQuotaStatus,
} from "@/api/queries";
import type { components } from "@/api/schema";
import { ErrorBanner } from "@/components/ErrorBanner";
import { ListEmpty } from "@/components/ListEmpty";
import { PageHeader } from "@/components/PageHeader";
import { PageSkeleton } from "@/components/PageSkeleton";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { formatCompact, formatCost, formatDuration } from "@/lib/format";

type Schemas = components["schemas"];
type ProviderUsage = Schemas["ProviderAccountUsageDto"];
type Window = Schemas["UsageWindowDto"];
type Metric = Schemas["QuotaMetricDto"];

const capitalize = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

function ProgressBar({ pct, label }: { pct: number; label: string }) {
  const clamped = Math.min(100, Math.max(0, pct));
  const color =
    pct >= 80 ? "bg-destructive" : pct >= 50 ? "bg-amber-500" : "bg-primary";
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(clamped)}
      className="h-2 w-full overflow-hidden rounded-full bg-muted"
    >
      <div className={`h-full ${color}`} style={{ width: `${clamped}%` }} />
    </div>
  );
}

function WindowRow({ w }: { w: Window }) {
  if (w.is_balance_info) {
    return (
      <div className="space-y-1">
        <div className="flex justify-between gap-4 text-sm">
          <span>{w.label}</span>
          <span className="text-muted-foreground">Balance</span>
        </div>
        <ul className="text-muted-foreground text-sm">
          {w.sub_items.map((s) => (
            <li key={s.label}>{s.label}</li>
          ))}
        </ul>
      </div>
    );
  }
  const resets =
    w.resets_at_ms == null
      ? null
      : `resets in ${formatDuration(w.resets_at_ms - Date.now())}`;
  return (
    <div className="space-y-1">
      <div className="flex justify-between gap-4 text-sm">
        <span>{w.label}</span>
        <span className="tabular-nums">{w.used_pct.toFixed(1)}%</span>
      </div>
      <ProgressBar pct={w.used_pct} label={`${w.label} usage`} />
      <div className="flex justify-between gap-4 text-muted-foreground text-xs">
        <span>
          {w.used != null && w.limit != null
            ? `${formatCompact(w.used)} / ${formatCompact(w.limit)}`
            : ""}
        </span>
        <span>{resets}</span>
      </div>
      {w.sub_items.length > 0 && (
        <ul className="text-muted-foreground text-xs">
          {w.sub_items.map((s) => (
            <li key={s.label}>
              {s.label}: {formatCompact(s.used)}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function ProviderCard({ p }: { p: ProviderUsage }) {
  const usage = p.model_usage;
  const hasProxyData =
    p.monthly_cost_usd != null ||
    (usage != null &&
      (usage.total_tokens > 0 || (usage.model_breakdown ?? []).length > 0));
  return (
    <Card size="sm" role="article" aria-label={p.provider}>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          {p.provider}
          {p.plan && p.status === "available" && (
            <Badge variant="secondary">{capitalize(p.plan)}</Badge>
          )}
          {p.status === "error" && <Badge variant="destructive">Error</Badge>}
        </CardTitle>
      </CardHeader>
      <CardContent className="space-y-4">
        {p.status === "not_supported" && (
          <p className="text-muted-foreground text-sm">
            No account usage API available for this provider.
          </p>
        )}
        {p.status === "error" && (
          <p role="alert" className="text-destructive text-sm">
            Failed to fetch usage data: {p.error_message ?? "no details"}
          </p>
        )}
        {p.status === "available" && (
          <>
            {p.windows.length > 0 && (
              <section className="space-y-3">
                <h3 className="font-medium text-muted-foreground text-xs uppercase">
                  Upstream API
                </h3>
                {p.windows.map((w) => (
                  <WindowRow key={w.label} w={w} />
                ))}
              </section>
            )}
            {hasProxyData && (
              <section className="space-y-2">
                <h3 className="font-medium text-muted-foreground text-xs uppercase">
                  Proxy log (estimated)
                </h3>
                {p.monthly_cost_usd != null && (
                  <div className="flex justify-between gap-4 text-sm">
                    <span>Monthly expenses (30d)</span>
                    <span className="tabular-nums">
                      {formatCost(p.monthly_cost_usd)}
                    </span>
                  </div>
                )}
                {usage && (
                  <>
                    <div className="flex justify-between gap-4 text-sm">
                      <span>Model usage (24h)</span>
                      <span className="text-muted-foreground tabular-nums">
                        {formatCompact(usage.total_tokens)} tokens,{" "}
                        {formatCompact(usage.total_calls)} calls
                      </span>
                    </div>
                    {(usage.model_breakdown ?? []).length > 0 && (
                      <table className="w-full text-sm">
                        <thead className="text-left text-muted-foreground text-xs">
                          <tr>
                            <th className="font-normal">Model</th>
                            <th className="text-right font-normal">Tokens</th>
                            <th className="text-right font-normal">Calls</th>
                            <th className="text-right font-normal">Cost</th>
                          </tr>
                        </thead>
                        <tbody>
                          {(usage.model_breakdown ?? []).map((m) => (
                            <tr key={m.model}>
                              <td className="font-mono text-xs">{m.model}</td>
                              <td className="text-right tabular-nums">
                                {formatCompact(m.tokens)}
                              </td>
                              <td className="text-right tabular-nums">
                                {formatCompact(m.calls)}
                              </td>
                              <td className="text-right tabular-nums">
                                {formatCost(m.cost_usd ?? 0)}
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    )}
                  </>
                )}
              </section>
            )}
          </>
        )}
      </CardContent>
    </Card>
  );
}

const STATE_LABEL = {
  ok: "OK",
  warn: "Warning",
  rejecting: "Exceeded",
} as const;

function MetricCell({ name, m }: { name: string; m: Metric }) {
  if (m.state === "unconfigured") {
    return (
      <div className="space-y-1 text-sm">
        <div className="text-muted-foreground">{name}</div>
        <div className="text-muted-foreground text-xs">No limit</div>
      </div>
    );
  }
  const variant =
    m.state === "rejecting"
      ? "destructive"
      : m.state === "warn"
        ? "outline"
        : "secondary";
  return (
    <div className="space-y-1 text-sm">
      <div className="flex items-center justify-between gap-2">
        <span className="text-muted-foreground">{name}</span>
        <Badge variant={variant}>{STATE_LABEL[m.state]}</Badge>
      </div>
      <ProgressBar pct={m.pct} label={`${name} quota`} />
      <div className="text-xs tabular-nums">
        {m.used} / {m.max ?? "-"}
      </div>
    </div>
  );
}

function QuotaSection() {
  const { data, error, refetch } = useQuotaStatus();
  return (
    <section className="space-y-3">
      <h2 className="font-semibold text-lg">Local quotas</h2>
      {error && <ErrorBanner error={error} onRetry={() => void refetch()} />}
      {data && data.quotas.length === 0 && (
        <p className="text-muted-foreground text-sm">
          No quota rules configured.
        </p>
      )}
      <div className="grid gap-3 md:grid-cols-2">
        {data?.quotas.map((q) => (
          <Card
            key={`${q.provider} ${q.window}`}
            size="sm"
            role="group"
            aria-label={`${q.provider} ${q.window}`}
          >
            <CardHeader>
              <CardTitle>{q.provider}</CardTitle>
              <CardDescription>
                {q.window}, resets in {formatDuration(q.window_resets_in_ms)}
              </CardDescription>
            </CardHeader>
            <CardContent className="grid grid-cols-3 gap-3">
              <MetricCell name="Requests" m={q.requests} />
              <MetricCell name="Input" m={q.input_tokens} />
              <MetricCell name="Output" m={q.output_tokens} />
            </CardContent>
          </Card>
        ))}
      </div>
    </section>
  );
}

export function AccountScreen() {
  const { data, error, isPending, isFetching, refetch } = useAccountUsage();
  const quota = useQuotaStatus();

  return (
    <div className="space-y-6">
      <PageHeader
        title="Account"
        description="Balances, plan limits and quota for each provider account."
        actions={
          <>
            <p className="text-muted-foreground text-sm">
              Auto-refreshes every {ACCOUNT_REFRESH_MS / 1000} s
            </p>
            <Button
              variant="outline"
              size="sm"
              disabled={isFetching}
              onClick={() => {
                void refetch();
                void quota.refetch();
              }}
            >
              <RefreshCw
                aria-hidden
                className={isFetching ? "animate-spin" : ""}
              />
              Refresh
            </Button>
          </>
        }
      />

      {error && <ErrorBanner error={error} onRetry={() => void refetch()} />}
      {isPending && !error && <PageSkeleton rows={2} />}
      {data && data.providers.length === 0 && (
        <ListEmpty
          icon={UserRound}
          title="No providers with account usage."
          description="Providers whose kind reports balances or plan limits show up here."
        />
      )}
      <div className="grid gap-4 lg:grid-cols-2">
        {data?.providers.map((p) => (
          <ProviderCard key={p.provider} p={p} />
        ))}
      </div>

      <QuotaSection />
    </div>
  );
}
