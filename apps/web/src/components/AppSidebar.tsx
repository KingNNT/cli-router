import { Link, useNavigate, useRouterState } from "@tanstack/react-router";
import {
  Activity,
  ArrowLeftRight,
  BarChart3,
  Boxes,
  ChevronLeft,
  ChevronRight,
  Gauge,
  KeyRound,
  KeySquare,
  Laptop,
  LogOut,
  type LucideIcon,
  Route,
  Settings,
  UserRound,
  Users,
} from "lucide-react";
import { useLogout, useMe } from "@/auth/session";
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  useSidebar,
} from "@/components/ui/sidebar";

type NavItem = {
  to: string;
  label: string;
  icon: LucideIcon;
  /** Shown only to users holding this permission (what the page's data needs). */
  permission?: string;
};

const GROUPS: { label: string; items: NavItem[] }[] = [
  {
    label: "Overview",
    items: [
      {
        to: "/status",
        label: "Status",
        icon: Activity,
        permission: "usage.read",
      },
      {
        to: "/usage",
        label: "Usage",
        icon: BarChart3,
        permission: "usage.read",
      },
      {
        to: "/local-usage",
        label: "Local usage",
        icon: Laptop,
        permission: "usage.read",
      },
      {
        to: "/requests",
        label: "Requests",
        icon: ArrowLeftRight,
        permission: "usage.read",
      },
      {
        to: "/account",
        label: "Account",
        icon: UserRound,
        permission: "usage.read_all",
      },
    ],
  },
  {
    label: "Configure",
    items: [
      {
        to: "/credentials",
        label: "Credentials",
        icon: KeyRound,
        permission: "credentials.read",
      },
      {
        to: "/models",
        label: "Models",
        icon: Boxes,
        permission: "credentials.read",
      },
      {
        to: "/quota",
        label: "Quota",
        icon: Gauge,
        permission: "credentials.read",
      },
      {
        to: "/settings",
        label: "Settings",
        icon: Settings,
        permission: "credentials.read",
      },
    ],
  },
  {
    label: "Access",
    items: [
      {
        to: "/keys",
        label: "Keys",
        icon: KeySquare,
        permission: "keys.manage",
      },
      {
        to: "/users",
        label: "Users & Roles",
        icon: Users,
        permission: "users.manage",
      },
    ],
  },
];

export function AppSidebar() {
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const { data: me } = useMe();
  const held = new Set(me?.permissions ?? []);
  const groups = GROUPS.map((group) => ({
    ...group,
    items: group.items.filter((i) => !i.permission || held.has(i.permission)),
  })).filter((group) => group.items.length > 0);
  return (
    <Sidebar collapsible="icon">
      <SidebarHeader>
        <SidebarMenu>
          <SidebarMenuItem>
            <SidebarMenuButton size="lg" asChild>
              <Link to="/status" aria-label="llm-hub home">
                <span className="flex size-8 items-center justify-center rounded-md bg-sidebar-primary text-sidebar-primary-foreground">
                  <Route className="size-4" aria-hidden />
                </span>
                <span className="flex flex-col leading-tight group-data-[collapsible=icon]:hidden">
                  <span className="font-semibold">llm-hub</span>
                  <span className="text-muted-foreground text-xs">proxy</span>
                </span>
              </Link>
            </SidebarMenuButton>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarHeader>
      <SidebarContent>
        <nav aria-label="Main">
          {groups.map((group) => (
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
      <SidebarFooter>
        <SignOut username={me?.username} />
      </SidebarFooter>
      <SidebarEdgeToggle />
    </Sidebar>
  );
}

function SignOut({ username }: { username?: string }) {
  const navigate = useNavigate();
  const logout = useLogout();
  return (
    <SidebarMenu>
      <SidebarMenuItem className="px-2 text-muted-foreground text-xs group-data-[collapsible=icon]:hidden">
        Signed in as{" "}
        <span className="font-medium text-sidebar-foreground">{username}</span>
      </SidebarMenuItem>
      <SidebarMenuItem>
        <SidebarMenuButton
          tooltip="Sign out"
          disabled={logout.isPending}
          onClick={() =>
            logout.mutate(undefined, {
              onSettled: () => void navigate({ to: "/login", replace: true }),
            })
          }
        >
          <LogOut aria-hidden />
          <span className="group-data-[collapsible=icon]:hidden">Sign out</span>
        </SidebarMenuButton>
      </SidebarMenuItem>
    </SidebarMenu>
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
