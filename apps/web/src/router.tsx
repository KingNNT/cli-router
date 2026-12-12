import {
  createRootRoute,
  createRoute,
  createRouter,
  type RouterHistory,
  redirect,
} from "@tanstack/react-router";
import { RootLayout } from "./components/RootLayout";
import { Placeholder } from "./routes/placeholder";
import { ProvidersScreen } from "./routes/providers";
import { QuotaScreen } from "./routes/quota";
import { RoutingScreen } from "./routes/routing";
import { SettingsScreen } from "./routes/settings";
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

const providersRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/providers",
  component: ProvidersScreen,
});

const routingRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/routing",
  component: RoutingScreen,
});

const quotaRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/quota",
  component: QuotaScreen,
});

const settingsRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/settings",
  component: SettingsScreen,
});

// Screens not built yet; each later task swaps in its real component.
const placeholderRoute = <TPath extends string>(path: TPath, title: string) =>
  createRoute({
    getParentRoute: () => rootRoute,
    path,
    component: () => <Placeholder title={title} />,
  });

const routeTree = rootRoute.addChildren([
  indexRoute,
  statusRoute,
  providersRoute,
  routingRoute,
  quotaRoute,
  placeholderRoute("/requests", "Requests"),
  placeholderRoute("/usage", "Usage"),
  placeholderRoute("/account", "Account"),
  settingsRoute,
]);

export function createAppRouter(history?: RouterHistory) {
  return createRouter({ routeTree, basepath: "/ui", history });
}

export type AppRouter = ReturnType<typeof createAppRouter>;

declare module "@tanstack/react-router" {
  interface Register {
    router: AppRouter;
  }
}
