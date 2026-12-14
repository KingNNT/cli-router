import { STATUS_REFRESH_MS, useStatus } from "@/api/queries";
import { ErrorBanner } from "@/components/ErrorBanner";
import { PageHeader } from "@/components/PageHeader";
import { PageSkeleton } from "@/components/PageSkeleton";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { formatDateTime, formatNumber, formatUptime } from "@/lib/format";

function Stat({
  label,
  value,
  hint,
}: {
  label: string;
  value: string;
  hint?: string;
}) {
  return (
    <Card size="sm">
      <CardHeader>
        <CardDescription>{label}</CardDescription>
        <CardTitle className="text-2xl tabular-nums">{value}</CardTitle>
        {hint && <CardDescription>{hint}</CardDescription>}
      </CardHeader>
    </Card>
  );
}

function Breakdown({
  title,
  counts,
}: {
  title: string;
  counts: Record<string, number>;
}) {
  const rows = Object.entries(counts).sort(([, a], [, b]) => b - a);
  return (
    <Card size="sm">
      <CardHeader>
        <CardTitle>{title}</CardTitle>
      </CardHeader>
      <CardContent>
        {rows.length === 0 ? (
          <p className="text-muted-foreground text-sm">None yet</p>
        ) : (
          <dl className="space-y-1 text-sm">
            {rows.map(([key, count]) => (
              <div key={key} className="flex justify-between gap-4">
                <dt className="truncate text-muted-foreground">{key}</dt>
                <dd className="tabular-nums">{formatNumber(count)}</dd>
              </div>
            ))}
          </dl>
        )}
      </CardContent>
    </Card>
  );
}

export function StatusScreen() {
  const { data, error, isPending, refetch } = useStatus();

  return (
    <div className="space-y-6">
      <PageHeader
        title="Status"
        description="Health of the proxy since it started."
        actions={
          <p className="text-muted-foreground text-sm">
            Auto-refreshes every {STATUS_REFRESH_MS / 1000} s
          </p>
        }
      />

      {error && <ErrorBanner error={error} onRetry={() => void refetch()} />}

      {isPending && !error && <PageSkeleton rows={2} />}

      {data && (
        <>
          <section className="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
            <Stat
              label="Uptime"
              value={formatUptime(data.uptime_seconds)}
              hint={`Since ${formatDateTime(data.started_at_ms)}`}
            />
            <Stat
              label="Total requests"
              value={formatNumber(data.total_requests)}
            />
            <Stat
              label="Translations"
              value={formatNumber(data.translations_completed)}
              hint={`${formatNumber(data.translations_failed)} failed`}
            />
            <Stat
              label="Session affinity"
              value={data.affinity.enabled ? "On" : "Off"}
              hint={data.affinity.headers.join(", ") || undefined}
            />
          </section>
          <section className="grid gap-4 md:grid-cols-3">
            <Breakdown
              title="Requests by status"
              counts={data.requests_by_status}
            />
            <Breakdown
              title="Requests by provider"
              counts={data.requests_by_provider}
            />
            <Breakdown
              title="Translation directions"
              counts={data.translation_directions}
            />
          </section>
        </>
      )}
    </div>
  );
}
