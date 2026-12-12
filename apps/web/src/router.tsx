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
  placeholderRoute("/routing", "Routing"),
  placeholderRoute("/quota", "Quota"),
  placeholderRoute("/requests", "Requests"),
  placeholderRoute("/usage", "Usage"),
  placeholderRoute("/account", "Account"),
  placeholderRoute("/settings", "Settings"),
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
