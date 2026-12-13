import { Link, type LinkProps } from "@tanstack/react-router";
import {
  Activity,
  ArrowLeftRight,
  BarChart3,
  Boxes,
  Gauge,
  type LucideIcon,
  Server,
  Settings,
  UserRound,
  Waypoints,
} from "lucide-react";

type NavItem = { to: LinkProps["to"]; label: string; icon: LucideIcon };

const NAV: NavItem[] = [
  { to: "/status", label: "Status", icon: Activity },
  { to: "/providers", label: "Providers", icon: Server },
  { to: "/routing", label: "Routing", icon: Waypoints },
  { to: "/models", label: "Models", icon: Boxes },
  { to: "/quota", label: "Quota", icon: Gauge },
  { to: "/requests", label: "Requests", icon: ArrowLeftRight },
  { to: "/usage", label: "Usage", icon: BarChart3 },
  { to: "/account", label: "Account", icon: UserRound },
  { to: "/settings", label: "Settings", icon: Settings },
];

export function Sidebar() {
  return (
    <aside className="w-56 shrink-0 border-sidebar-border border-r bg-sidebar text-sidebar-foreground">
      <div className="px-4 py-5 font-semibold text-sm tracking-tight">
        cli-router proxy
      </div>
      <nav aria-label="Main" className="flex flex-col gap-1 px-2">
        {NAV.map(({ to, label, icon: Icon }) => (
          <Link
            key={label}
            to={to}
            className="flex items-center gap-2 rounded-md px-3 py-2 text-sm hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
            activeProps={{
              className:
                "bg-sidebar-accent font-medium text-sidebar-accent-foreground",
            }}
          >
            <Icon className="size-4" aria-hidden />
            {label}
          </Link>
        ))}
      </nav>
    </aside>
  );
}
