import {
  createRootRoute,
  createRoute,
  createRouter,
  lazyRouteComponent,
  Outlet,
  type RouterHistory,
  redirect,
} from "@tanstack/react-router";
import { AuthGate } from "./auth/AuthGate";
import { RouteError, RoutePending } from "./components/RouteFallbacks";
import { LoginScreen } from "./routes/login";
import { StatusScreen } from "./routes/status";

const rootRoute = createRootRoute({ component: Outlet });

const loginRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/login",
  validateSearch: (search: Record<string, unknown>): { redirect?: string } => ({
    redirect: typeof search.redirect === "string" ? search.redirect : undefined,
  }),
  component: LoginScreen,
});

/** Every page but `/login`: needs a session, renders inside the sidebar layout. */
const appRoute = createRoute({
  getParentRoute: () => rootRoute,
  id: "app",
  component: AuthGate,
});

const indexRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/",
  beforeLoad: () => {
    throw redirect({ to: "/status", replace: true });
  },
});

const statusRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/status",
  component: StatusScreen,
});

const credentialsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/credentials",
  component: lazyRouteComponent(
    () => import("./routes/accounts"),
    "AccountsScreen",
  ),
});

const modelsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/models",
  component: lazyRouteComponent(
    () => import("./routes/models"),
    "ModelsScreen",
  ),
});

const quotaRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/quota",
  component: lazyRouteComponent(() => import("./routes/quota"), "QuotaScreen"),
});

const settingsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/settings",
  component: lazyRouteComponent(
    () => import("./routes/settings"),
    "SettingsScreen",
  ),
});

const requestsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/requests",
  validateSearch: (search: Record<string, unknown>): { key?: number } => ({
    key: typeof search.key === "number" ? search.key : undefined,
  }),
  component: lazyRouteComponent(
    () => import("./routes/requests"),
    "RequestsScreen",
  ),
});

const usageRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/usage",
  component: lazyRouteComponent(() => import("./routes/usage"), "UsageScreen"),
});

const localUsageRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/local-usage",
  component: lazyRouteComponent(
    () => import("./routes/localUsage"),
    "LocalUsageScreen",
  ),
});

const accountRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/account",
  component: lazyRouteComponent(
    () => import("./routes/account"),
    "AccountScreen",
  ),
});

const keysRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/keys",
  component: lazyRouteComponent(() => import("./routes/keys"), "KeysScreen"),
});

const usersRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/users",
  component: lazyRouteComponent(() => import("./routes/users"), "UsersScreen"),
});

const appRoutes = appRoute.addChildren([
  indexRoute,
  statusRoute,
  credentialsRoute,
  modelsRoute,
  quotaRoute,
  requestsRoute,
  usageRoute,
  localUsageRoute,
  accountRoute,
  settingsRoute,
  keysRoute,
  usersRoute,
]);

const routeTree = rootRoute.addChildren([loginRoute, appRoutes]);

export function createAppRouter(history?: RouterHistory) {
  return createRouter({
    routeTree,
    basepath: "/ui",
    history,
    defaultPendingComponent: RoutePending,
    defaultPendingMs: 150,
    defaultErrorComponent: ({ error }) => <RouteError error={error} />,
  });
}

export type AppRouter = ReturnType<typeof createAppRouter>;

declare module "@tanstack/react-router" {
  interface Register {
    router: AppRouter;
  }
}
