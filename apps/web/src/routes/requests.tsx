import { useNavigate, useSearch } from "@tanstack/react-router";
import { ArrowLeftRight, ChevronRight, RefreshCw } from "lucide-react";
import { type ReactNode, useEffect, useMemo, useState } from "react";
import { useKeys, useRecentRequests } from "@/api/queries";
import type { components } from "@/api/schema";
import { useCan } from "@/auth/session";
import { ErrorBanner } from "@/components/ErrorBanner";
import { ListEmpty } from "@/components/ListEmpty";
import { OptionSelect } from "@/components/OptionSelect";
import { PageHeader } from "@/components/PageHeader";
import { PageSkeleton } from "@/components/PageSkeleton";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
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

function RequestRow({ item, onOpen }: { item: Item; onOpen: () => void }) {
  return (
    <TableRow className="cursor-pointer" onClick={onOpen}>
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
      <TableCell className="w-8 p-0">
        <Button
          size="icon"
          variant="ghost"
          aria-label={`Details for ${item.id}`}
          onClick={(e) => {
            e.stopPropagation();
            onOpen();
          }}
        >
          <ChevronRight aria-hidden />
        </Button>
      </TableCell>
    </TableRow>
  );
}

function DetailRow({ label, value }: { label: string; value: ReactNode }) {
  return (
    <div className="grid grid-cols-[8rem_1fr] gap-2 py-1.5 text-sm">
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="break-words">{value}</dd>
    </div>
  );
}

function RequestDetails({
  item,
  onClose,
}: {
  item: Item | undefined;
  onClose: () => void;
}) {
  return (
    <Sheet
      open={item !== undefined}
      onOpenChange={(open) => !open && onClose()}
    >
      <SheetContent className="w-full overflow-y-auto sm:max-w-md">
        {item && (
          <>
            <SheetHeader>
              <SheetTitle>Request</SheetTitle>
              <SheetDescription className="font-mono text-xs">
                {item.id}
              </SheetDescription>
            </SheetHeader>
            <dl className="divide-y px-4">
              <DetailRow
                label="Status"
                value={<StatusBadge status={item.status} />}
              />
              <DetailRow
                label="Started"
                value={formatDateTime(item.started_at_ms)}
              />
              <DetailRow
                label="Finished"
                value={
                  item.finished_at_ms == null
                    ? "-"
                    : formatDateTime(item.finished_at_ms)
                }
              />
              <DetailRow label="Provider" value={item.provider} />
              <DetailRow
                label="Model"
                value={<span className="font-mono">{item.model}</span>}
              />
              <DetailRow
                label="Upstream model"
                value={
                  <span className="font-mono">
                    {item.upstream_model ?? "-"}
                  </span>
                }
              />
              <DetailRow
                label="Translation"
                value={item.translation_direction ?? "none"}
              />
              <DetailRow
                label="Input tokens"
                value={tokens(item.input_tokens)}
              />
              <DetailRow
                label="Output tokens"
                value={tokens(item.output_tokens)}
              />
              <DetailRow
                label="Cache read"
                value={tokens(item.cache_read_tokens)}
              />
              <DetailRow
                label="Cache write"
                value={tokens(item.cache_creation_tokens)}
              />
              <DetailRow
                label="Cost"
                value={item.cost_usd == null ? "-" : formatCost(item.cost_usd)}
              />
              {item.error_message && (
                <DetailRow
                  label="Error"
                  value={
                    <pre className="whitespace-pre-wrap font-mono text-destructive text-xs">
                      {item.error_message}
                    </pre>
                  }
                />
              )}
            </dl>
          </>
        )}
      </SheetContent>
    </Sheet>
  );
}

/** Filters requests by virtual key through `?key=`; only for `keys.manage`. */
function KeyFilter({
  value,
  onChange,
}: {
  value: number | undefined;
  onChange: (key: number | undefined) => void;
}) {
  const canManage = useCan("keys.manage");
  const { data: keys } = useKeys(canManage);
  if (!canManage) return null;
  return (
    <OptionSelect
      label="Key"
      className="w-44"
      value={value === undefined ? "" : String(value)}
      options={[
        { value: "", label: "All keys" },
        ...(keys ?? []).map((k) => ({ value: String(k.id), label: k.name })),
      ]}
      onChange={(v) => onChange(v === "" ? undefined : Number(v))}
    />
  );
}

export function RequestsScreen() {
  const { key } = useSearch({ from: "/app/requests" });
  const navigate = useNavigate();
  const [offset, setOffset] = useState(0);
  const [provider, setProvider] = useState("");
  const [status, setStatus] = useState("");
  const [model, setModel] = useState("");
  const [openId, setOpenId] = useState<string | null>(null);
  const { data, error, isPending, isFetching, isPlaceholderData, refetch } =
    useRecentRequests(REQUESTS_PAGE_SIZE, offset, key);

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
      <PageHeader
        title="Requests"
        description="Every request the proxy served, newest first."
        actions={
          <>
            <KeyFilter
              value={key}
              onChange={(next) => {
                goTo(0);
                void navigate({
                  to: "/requests",
                  search: { key: next },
                  replace: true,
                });
              }}
            />
            <Button
              variant="outline"
              size="sm"
              onClick={() => void refetch()}
              disabled={isFetching}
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

      {data && total === 0 && (
        <ListEmpty
          icon={ArrowLeftRight}
          title={
            key === undefined ? "No requests yet" : "No requests with this key"
          }
          description="They appear here once the proxy serves traffic."
        />
      )}

      {data && total > 0 && (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <OptionSelect
              label="Provider"
              className="w-44"
              value={provider}
              options={[
                { value: "", label: "All providers" },
                ...providers.map((p) => ({ value: p, label: p })),
              ]}
              onChange={setProvider}
            />
            <OptionSelect
              label="Status"
              className="w-40"
              value={status}
              options={[
                { value: "", label: "All statuses" },
                ...STATUSES.map((st) => ({ value: st, label: st })),
              ]}
              onChange={setStatus}
            />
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
            <Card className="py-0">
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
                    <TableHead>
                      <span className="sr-only">Details</span>
                    </TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {visible.map((item) => (
                    <RequestRow
                      key={item.id}
                      item={item}
                      onOpen={() => setOpenId(item.id)}
                    />
                  ))}
                </TableBody>
              </Table>
            </Card>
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

      <RequestDetails
        item={items?.find((i) => i.id === openId)}
        onClose={() => setOpenId(null)}
      />
    </div>
  );
}
