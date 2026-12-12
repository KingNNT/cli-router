import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "./client";
import { unwrap } from "./errors";
import type { components } from "./schema";

type Schemas = components["schemas"];

export const queryKeys = {
  status: ["status"],
  config: ["config"],
  providerKinds: ["provider-kinds"],
} as const;

export const STATUS_REFRESH_MS = 5_000;

export function useStatus() {
  return useQuery({
    queryKey: queryKeys.status,
    queryFn: async () => unwrap(await api.GET("/admin/status")),
    refetchInterval: STATUS_REFRESH_MS,
  });
}

export function useConfig() {
  return useQuery({
    queryKey: queryKeys.config,
    queryFn: async () => unwrap(await api.GET("/admin/config")),
  });
}

export function useProviderKinds() {
  return useQuery({
    queryKey: queryKeys.providerKinds,
    queryFn: async () => unwrap(await api.GET("/admin/provider-kinds")),
    staleTime: Number.POSITIVE_INFINITY,
  });
}

/**
 * Base for every config-writing mutation hook: refetches `["config"]` after
 * a successful save. Screen hooks wrap it, e.g.
 * `useConfigMutation(async (body: X) => unwrap(await api.PUT("/admin/quota", { body })))`.
 */
export function useConfigMutation<TVariables, TData>(
  mutationFn: (variables: TVariables) => Promise<TData>,
) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn,
    onSuccess: () =>
      queryClient.invalidateQueries({ queryKey: queryKeys.config }),
  });
}

/**
 * Config mutation whose response is the updated `ConfigPayload`: shows it
 * right away, then refetches to stay in step with the daemon.
 */
function useConfigPayloadMutation<TVariables>(
  mutationFn: (variables: TVariables) => Promise<Schemas["ConfigPayload"]>,
) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn,
    onSuccess: (config) => {
      queryClient.setQueryData(queryKeys.config, config);
      return queryClient.invalidateQueries({ queryKey: queryKeys.config });
    },
  });
}

export const useCreateProvider = () =>
  useConfigPayloadMutation(async (body: Schemas["ProviderPayload"]) =>
    unwrap(await api.POST("/admin/providers", { body })),
  );

export const useUpdateProvider = () =>
  useConfigPayloadMutation(
    async ({
      name,
      body,
    }: {
      name: string;
      body: Schemas["ProviderUpdateRequest"];
    }) =>
      unwrap(
        await api.PUT("/admin/providers/{name}", {
          params: { path: { name } },
          body,
        }),
      ),
  );

export const useDeleteProvider = () =>
  useConfigPayloadMutation(async (name: string) =>
    unwrap(
      await api.DELETE("/admin/providers/{name}", {
        params: { path: { name } },
      }),
    ),
  );

export function useTestProvider() {
  return useMutation({
    mutationFn: async ({ name, model }: { name: string; model: string }) =>
      unwrap(
        await api.POST("/admin/providers/{name}/test", {
          params: { path: { name } },
          body: { model },
        }),
      ),
  });
}
