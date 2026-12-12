import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "./client";
import { unwrap } from "./errors";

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
