import type { ReactNode } from "react";
import { Separator } from "@/components/ui/separator";
import { SidebarTrigger } from "@/components/ui/sidebar";

/** Mobile-only bar that opens the sidebar sheet; desktop uses the edge arrow. */
export function MobileHeader() {
  return (
    <header className="flex h-12 items-center gap-2 border-b px-4 md:hidden">
      <SidebarTrigger aria-label="Toggle sidebar" />
      <Separator orientation="vertical" className="h-4" />
      <span className="text-muted-foreground text-sm">cli-router proxy</span>
    </header>
  );
}

type PageHeaderProps = {
  title: string;
  description?: ReactNode;
  /** Right-aligned controls (filters, refresh, add buttons). */
  actions?: ReactNode;
};

export function PageHeader({ title, description, actions }: PageHeaderProps) {
  return (
    <div className="flex flex-wrap items-start justify-between gap-4">
      <div className="space-y-1">
        <h1 className="font-semibold text-2xl tracking-tight">{title}</h1>
        {description && (
          <p className="max-w-2xl text-muted-foreground text-sm">
            {description}
          </p>
        )}
      </div>
      {actions && (
        <div className="flex flex-wrap items-center gap-2">{actions}</div>
      )}
    </div>
  );
}
