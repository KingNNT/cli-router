import {
  createRootRoute,
  createRoute,
  createRouter,
  lazyRouteComponent,
  type RouterHistory,
  redirect,
} from "@tanstack/react-router";
import { RootLayout } from "./components/RootLayout";
import { RouteError, RoutePending } from "./components/RouteFallbacks";
import { StatusScreen } from "./routes/status";

const rootRoute = createRootRoute({ component: RootLayout });

const indexRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/",
  beforeLoad: () => {
    throw redirect({ to: "/status", replace: true });
  },
});

const statusRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/status",
  component: StatusScreen,
});

const credentialsRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/credentials",
  component: lazyRouteComponent(
    () => import("./routes/accounts"),
    "AccountsScreen",
  ),
});

const modelsRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/models",
  component: lazyRouteComponent(
    () => import("./routes/models"),
    "ModelsScreen",
  ),
});

const quotaRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/quota",
  component: lazyRouteComponent(() => import("./routes/quota"), "QuotaScreen"),
});

const settingsRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/settings",
  component: lazyRouteComponent(
    () => import("./routes/settings"),
    "SettingsScreen",
  ),
});

const requestsRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/requests",
  component: lazyRouteComponent(
    () => import("./routes/requests"),
    "RequestsScreen",
  ),
});

const usageRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/usage",
  component: lazyRouteComponent(() => import("./routes/usage"), "UsageScreen"),
});

const accountRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/account",
  component: lazyRouteComponent(
    () => import("./routes/account"),
    "AccountScreen",
  ),
});

const museRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/muse",
  component: lazyRouteComponent(() => import("./routes/muse"), "MuseScreen"),
});

const routeTree = rootRoute.addChildren([
  indexRoute,
  statusRoute,
  credentialsRoute,
  modelsRoute,
  quotaRoute,
  requestsRoute,
  usageRoute,
  accountRoute,
  settingsRoute,
  museRoute,
]);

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
