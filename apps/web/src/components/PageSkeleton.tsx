import { Skeleton } from "@/components/ui/skeleton";

/** Placeholder while a page's data loads. */
export function PageSkeleton({ rows = 3 }: { rows?: number }) {
  return (
    <div
      className="space-y-4"
      role="status"
      aria-busy="true"
      aria-label="Loading"
    >
      {Array.from({ length: rows }, (_, i) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: static placeholders
        <Skeleton key={i} className="h-24 w-full rounded-xl" />
      ))}
    </div>
  );
}
