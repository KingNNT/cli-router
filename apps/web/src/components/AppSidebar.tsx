import { Link, useRouterState } from "@tanstack/react-router";
import {
  Activity,
  ArrowLeftRight,
  BarChart3,
  Boxes,
  ChevronLeft,
  ChevronRight,
  Clapperboard,
  Gauge,
  KeyRound,
  type LucideIcon,
  Route,
  Settings,
  UserRound,
} from "lucide-react";
import {
  Sidebar,
  SidebarContent,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  useSidebar,
} from "@/components/ui/sidebar";

type NavItem = { to: string; label: string; icon: LucideIcon };

const GROUPS: { label: string; items: NavItem[] }[] = [
  {
    label: "Overview",
    items: [
      { to: "/status", label: "Status", icon: Activity },
      { to: "/usage", label: "Usage", icon: BarChart3 },
      { to: "/requests", label: "Requests", icon: ArrowLeftRight },
      { to: "/account", label: "Account", icon: UserRound },
    ],
  },
  {
    label: "Configure",
    items: [
      { to: "/credentials", label: "Credentials", icon: KeyRound },
      { to: "/models", label: "Models", icon: Boxes },
      { to: "/quota", label: "Quota", icon: Gauge },
      { to: "/settings", label: "Settings", icon: Settings },
      { to: "/muse", label: "Muse video", icon: Clapperboard },
    ],
  },
];

export function AppSidebar() {
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  return (
    <Sidebar collapsible="icon">
      <SidebarHeader>
        <SidebarMenu>
          <SidebarMenuItem>
            <SidebarMenuButton size="lg" asChild>
              <Link to="/status" aria-label="cli-router home">
                <span className="flex size-8 items-center justify-center rounded-md bg-sidebar-primary text-sidebar-primary-foreground">
                  <Route className="size-4" aria-hidden />
                </span>
                <span className="flex flex-col leading-tight group-data-[collapsible=icon]:hidden">
                  <span className="font-semibold">cli-router</span>
                  <span className="text-muted-foreground text-xs">proxy</span>
                </span>
              </Link>
            </SidebarMenuButton>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarHeader>
      <SidebarContent>
        <nav aria-label="Main">
          {GROUPS.map((group) => (
            <SidebarGroup
              key={group.label}
              role="group"
              aria-labelledby={`nav-${group.label}`}
            >
              <SidebarGroupLabel id={`nav-${group.label}`}>
                {group.label}
              </SidebarGroupLabel>
              <SidebarGroupContent>
                <SidebarMenu>
                  {group.items.map(({ to, label, icon: Icon }) => (
                    <SidebarMenuItem key={to}>
                      <SidebarMenuButton
                        asChild
                        tooltip={label}
                        isActive={pathname === to}
                      >
                        <Link to={to}>
                          <Icon aria-hidden />
                          <span className="group-data-[collapsible=icon]:hidden">
                            {label}
                          </span>
                        </Link>
                      </SidebarMenuButton>
                    </SidebarMenuItem>
                  ))}
                </SidebarMenu>
              </SidebarGroupContent>
            </SidebarGroup>
          ))}
        </nav>
      </SidebarContent>
      <SidebarEdgeToggle />
    </Sidebar>
  );
}

/**
 * Desktop collapse/expand arrow: a tab on the sidebar's right edge, ~1/5
 * down. It starts 1px inside the sidebar to cover its right border, so the
 * tab reads as part of the sidebar.
 */
function SidebarEdgeToggle() {
  const { state, toggleSidebar } = useSidebar();
  const expanded = state === "expanded";
  const Icon = expanded ? ChevronLeft : ChevronRight;
  return (
    <button
      type="button"
      onClick={toggleSidebar}
      aria-label={expanded ? "Collapse sidebar" : "Expand sidebar"}
      aria-expanded={expanded}
      title={expanded ? "Collapse sidebar" : "Expand sidebar"}
      className="absolute top-[20%] -right-[15px] z-30 hidden h-8 w-4 items-center justify-center rounded-r-md border border-sidebar-border border-l-0 bg-sidebar text-muted-foreground transition-colors hover:text-sidebar-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-sidebar-ring md:flex"
    >
      <Icon className="size-4" aria-hidden />
    </button>
  );
}
