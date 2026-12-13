import { RefreshCw } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useRecentRequests } from "@/api/queries";
import type { components } from "@/api/schema";
import { ErrorBanner } from "@/components/ErrorBanner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  NativeSelect,
  NativeSelectOption,
} from "@/components/ui/native-select";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { formatCost, formatDateTime, formatNumber } from "@/lib/format";

type Item = components["schemas"]["RecentRequestItem"];

export const REQUESTS_PAGE_SIZE = 50;
const STATUSES = ["started", "completed", "errored"];

const tokens = (n?: number | null) => (n == null ? "-" : formatNumber(n));

function StatusBadge({ status }: { status: string }) {
  const variant =
    status === "errored"
      ? "destructive"
      : status === "completed"
        ? "secondary"
        : "outline";
  return <Badge variant={variant}>{status}</Badge>;
}

/** `alias → upstream` when routing sent a different model upstream. */
function modelLabel(item: Item) {
  const upstream = item.upstream_model;
  return upstream && upstream !== item.model
    ? `${item.model} → ${upstream}`
    : item.model;
}

function RequestRow({ item }: { item: Item }) {
  return (
    <TableRow>
      <TableCell className="whitespace-nowrap">
        {formatDateTime(item.started_at_ms)}
      </TableCell>
      <TableCell>{item.provider}</TableCell>
      <TableCell className="font-mono text-xs">{modelLabel(item)}</TableCell>
      <TableCell>
        <div className="flex flex-col items-start gap-1">
          <StatusBadge status={item.status} />
          {item.error_message && (
            <span className="max-w-xs break-words text-destructive text-xs">
              {item.error_message}
            </span>
          )}
        </div>
      </TableCell>
      <TableCell className="text-right tabular-nums">
        {tokens(item.input_tokens)}
      </TableCell>
      <TableCell className="text-right tabular-nums">
        {tokens(item.output_tokens)}
      </TableCell>
      <TableCell className="text-right tabular-nums">
        {tokens(
          item.cache_read_tokens == null && item.cache_creation_tokens == null
            ? null
            : (item.cache_read_tokens ?? 0) + (item.cache_creation_tokens ?? 0),
        )}
      </TableCell>
      <TableCell className="text-right tabular-nums">
        {item.cost_usd == null ? "-" : formatCost(item.cost_usd)}
      </TableCell>
      <TableCell className="text-muted-foreground text-xs">
        {item.translation_direction ?? ""}
      </TableCell>
    </TableRow>
  );
}

export function RequestsScreen() {
  const [offset, setOffset] = useState(0);
  const [provider, setProvider] = useState("");
  const [status, setStatus] = useState("");
  const [model, setModel] = useState("");
  const { data, error, isPending, isFetching, isPlaceholderData, refetch } =
    useRecentRequests(REQUESTS_PAGE_SIZE, offset);

  // Filter options come from the loaded page, so a page change clears them.
  const goTo = (next: number) => {
    setOffset(next);
    setProvider("");
    setStatus("");
    setModel("");
  };

  const items = data?.items;
  const providers = useMemo(
    () => [...new Set((items ?? []).map((i) => i.provider))].sort(),
    [items],
  );
  const visible = useMemo(() => {
    const needle = model.trim().toLowerCase();
    return (items ?? []).filter(
      (i) =>
        (!provider || i.provider === provider) &&
        (!status || i.status === status) &&
        (!needle || i.model.toLowerCase().includes(needle)),
    );
  }, [items, provider, status, model]);

  const total = data?.total_count ?? 0;
  const lastPageStart =
    Math.floor(Math.max(0, total - 1) / REQUESTS_PAGE_SIZE) *
    REQUESTS_PAGE_SIZE;
  const pastEnd = !isPlaceholderData && total > 0 && offset >= total;
  // The log shrank under us (e.g. rows were pruned): land on the last page.
  // biome-ignore lint/correctness/useExhaustiveDependencies: goTo is recreated each render
  useEffect(() => {
    if (pastEnd) goTo(lastPageStart);
  }, [pastEnd, lastPageStart]);
  const from = total === 0 ? 0 : offset + 1;
  const to = Math.min(offset + REQUESTS_PAGE_SIZE, total);
  const filtering = provider !== "" || status !== "" || model.trim() !== "";

  return (
    <div className="space-y-4">
      <header className="flex items-baseline justify-between gap-4">
        <h1 className="font-semibold text-2xl">Requests</h1>
        <Button
          variant="outline"
          size="sm"
          onClick={() => void refetch()}
          disabled={isFetching}
        >
          <RefreshCw aria-hidden className={isFetching ? "animate-spin" : ""} />
          Refresh
        </Button>
      </header>

      {error && <ErrorBanner error={error} onRetry={() => void refetch()} />}
      {isPending && !error && (
        <p className="text-muted-foreground text-sm">Loading…</p>
      )}

      {data && total === 0 && (
        <p className="text-muted-foreground text-sm">
          No requests yet. They appear here once the proxy serves traffic.
        </p>
      )}

      {data && total > 0 && (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <NativeSelect
              aria-label="Provider"
              value={provider}
              onChange={(e) => setProvider(e.target.value)}
            >
              <NativeSelectOption value="">All providers</NativeSelectOption>
              {providers.map((p) => (
                <NativeSelectOption key={p} value={p}>
                  {p}
                </NativeSelectOption>
              ))}
            </NativeSelect>
            <NativeSelect
              aria-label="Status"
              value={status}
              onChange={(e) => setStatus(e.target.value)}
            >
              <NativeSelectOption value="">All statuses</NativeSelectOption>
              {STATUSES.map((s) => (
                <NativeSelectOption key={s} value={s}>
                  {s}
                </NativeSelectOption>
              ))}
            </NativeSelect>
            <Input
              aria-label="Model"
              placeholder="Model contains…"
              className="w-56"
              value={model}
              onChange={(e) => setModel(e.target.value)}
            />
            <span className="text-muted-foreground text-xs">
              Filters this page only
            </span>
          </div>

          {visible.length === 0 ? (
            <p className="text-muted-foreground text-sm">
              No requests match the filters on this page.
            </p>
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>Started</TableHead>
                  <TableHead>Provider</TableHead>
                  <TableHead>Model</TableHead>
                  <TableHead>Status</TableHead>
                  <TableHead className="text-right">Input</TableHead>
                  <TableHead className="text-right">Output</TableHead>
                  <TableHead className="text-right">Cache</TableHead>
                  <TableHead className="text-right">Cost</TableHead>
                  <TableHead>Translation</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {visible.map((item) => (
                  <RequestRow key={item.id} item={item} />
                ))}
              </TableBody>
            </Table>
          )}

          <div className="flex items-center justify-between gap-4">
            <p className="text-muted-foreground text-sm">
              {isPlaceholderData
                ? "Loading page…"
                : `Showing ${from}-${to} of ${total}`}
              {!isPlaceholderData &&
                filtering &&
                ` (${visible.length} match on this page)`}
            </p>
            <div className="flex gap-2">
              <Button
                variant="outline"
                size="sm"
                disabled={offset === 0 || isPlaceholderData}
                onClick={() => goTo(Math.max(0, offset - REQUESTS_PAGE_SIZE))}
              >
                Previous
              </Button>
              <Button
                variant="outline"
                size="sm"
                disabled={
                  offset + REQUESTS_PAGE_SIZE >= total || isPlaceholderData
                }
                onClick={() => goTo(offset + REQUESTS_PAGE_SIZE)}
              >
                Next
              </Button>
            </div>
          </div>
        </>
      )}
    </div>
  );
}
