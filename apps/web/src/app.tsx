import {
  type DefaultOptions,
  MutationCache,
  QueryCache,
  QueryClient,
  QueryClientProvider,
} from "@tanstack/react-query";
import { RouterProvider } from "@tanstack/react-router";
import { hasStatus } from "./api/errors";
import { goToLogin } from "./auth/session";
import type { AppRouter } from "./router";

/**
 * The app's query client: any query or mutation that fails with 401 sends the
 * user to the login page, back to where they were once signed in.
 */
export function createQueryClient(
  router: AppRouter,
  defaultOptions?: DefaultOptions,
) {
  const onError = (error: unknown) => {
    if (hasStatus(error, 401)) goToLogin(router);
  };
  return new QueryClient({
    defaultOptions,
    queryCache: new QueryCache({ onError }),
    mutationCache: new MutationCache({ onError }),
  });
}

export function App({
  router,
  queryClient,
}: {
  router: AppRouter;
  queryClient: QueryClient;
}) {
  return (
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>
  );
}
