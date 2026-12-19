import {
  keepPreviousData,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { api } from "./client";
import { unwrap } from "./errors";
import type { components } from "./schema";

type Schemas = components["schemas"];

export const queryKeys = {
  status: ["status"],
  config: ["config"],
  credentialKinds: ["credential-kinds"],
  requests: (limit: number, offset: number, key?: number) =>
    ["requests", limit, offset, key ?? null] as const,
  usage: (from: number, to: number) => ["usage", from, to] as const,
  collectedUsage: (from: number, to: number) =>
    ["collected-usage", from, to] as const,
  accountUsage: ["account-usage"],
  quotaStatus: ["quota-status"],
  keys: ["keys"],
  users: ["users"],
  roles: ["roles"],
  permissions: ["permissions"],
} as const;

export const STATUS_REFRESH_MS = 5_000;
export const ACCOUNT_REFRESH_MS = 60_000;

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

export function useCredentialKinds() {
  return useQuery({
    queryKey: queryKeys.credentialKinds,
    queryFn: async () => unwrap(await api.GET("/admin/credential-kinds")),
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

export const useCreateCredential = () =>
  useConfigPayloadMutation(async (body: Schemas["CredentialPayload"]) =>
    unwrap(await api.POST("/admin/credentials", { body })),
  );

export const useUpdateCredential = () =>
  useConfigPayloadMutation(
    async ({
      name,
      body,
    }: {
      name: string;
      body: Schemas["CredentialUpdateRequest"];
    }) =>
      unwrap(
        await api.PUT("/admin/credentials/{name}", {
          params: { path: { name } },
          body,
        }),
      ),
  );

export const useDeleteCredential = () =>
  useConfigPayloadMutation(async (name: string) =>
    unwrap(
      await api.DELETE("/admin/credentials/{name}", {
        params: { path: { name } },
      }),
    ),
  );

export function useTestCredential() {
  return useMutation({
    mutationFn: async ({ name, model }: { name: string; model: string }) =>
      unwrap(
        await api.POST("/admin/credentials/{name}/test", {
          params: { path: { name } },
          body: { model },
        }),
      ),
  });
}

/** Server login endpoints: `/admin/oauth/{flow}/{start,complete}`. */
export type LoginFlow = "anthropic" | "openai" | "muse";

async function startLogin(flow: LoginFlow, credentialName: string) {
  const body = { credential_name: credentialName };
  switch (flow) {
    case "anthropic":
      return unwrap(await api.POST("/admin/oauth/anthropic/start", { body }));
    case "openai":
      return unwrap(await api.POST("/admin/oauth/openai/start", { body }));
    case "muse":
      return unwrap(await api.POST("/admin/oauth/muse/start", { body }));
  }
}

async function completeLogin(
  flow: LoginFlow,
  body: Schemas["CompleteOAuthRequest"],
) {
  switch (flow) {
    case "anthropic":
      return unwrap(
        await api.POST("/admin/oauth/anthropic/complete", { body }),
      );
    case "openai":
      return unwrap(await api.POST("/admin/oauth/openai/complete", { body }));
    case "muse":
      return unwrap(await api.POST("/admin/oauth/muse/complete", { body }));
  }
}

export function useStartLogin(flow: LoginFlow) {
  return useMutation({
    mutationFn: (credentialName: string) => startLogin(flow, credentialName),
  });
}

/**
 * Completes a login. The server answers 200 with `success: false` on failure
 * (and `pending: true` while a device login awaits approval); only a
 * successful answer updates `["config"]`.
 */
export function useCompleteLogin(flow: LoginFlow) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (body: Schemas["CompleteOAuthRequest"]) =>
      completeLogin(flow, body),
    onSuccess: (result) => {
      if (!result.success) return;
      if (result.config)
        queryClient.setQueryData(queryKeys.config, result.config);
      return queryClient.invalidateQueries({ queryKey: queryKeys.config });
    },
  });
}

/**
 * Why a login attempt failed, or null: the request's error, or the text of a
 * finished `success: false` answer (a pending answer is not a failure).
 */
export function loginFailure(complete: {
  error: unknown;
  data: Schemas["CompleteOAuthResponse"] | undefined;
}): unknown {
  if (complete.error) return complete.error;
  const result = complete.data;
  if (!result || result.success || result.pending) return null;
  return result.error || "Sign-in failed";
}

export const useUpdateModels = () =>
  useConfigPayloadMutation(async (body: Schemas["ModelsSectionPayload"]) =>
    unwrap(await api.PUT("/admin/models", { body })),
  );

export const useUpdateQuota = () =>
  useConfigPayloadMutation(async (body: Schemas["QuotaSectionPayload"]) =>
    unwrap(await api.PUT("/admin/quota", { body })),
  );

export const useUpdateSettings = () =>
  useConfigPayloadMutation(async (body: Schemas["SettingsPayload"]) =>
    unwrap(await api.PUT("/admin/settings", { body })),
  );

export function useRecentRequests(limit: number, offset: number, key?: number) {
  return useQuery({
    queryKey: queryKeys.requests(limit, offset, key),
    queryFn: async () =>
      unwrap(
        await api.GET("/admin/requests/recent", {
          params: {
            query:
              key === undefined ? { limit, offset } : { limit, offset, key },
          },
        }),
      ),
    placeholderData: keepPreviousData,
  });
}

export function useUsageSummary(from: number, to: number) {
  return useQuery({
    queryKey: queryKeys.usage(from, to),
    queryFn: async () =>
      unwrap(
        await api.GET("/admin/usage/summary", {
          params: { query: { from, to } },
        }),
      ),
    placeholderData: keepPreviousData,
  });
}

export function useCollectedUsageSummary(from: number, to: number) {
  return useQuery({
    queryKey: queryKeys.collectedUsage(from, to),
    queryFn: async () =>
      unwrap(
        await api.GET("/admin/collected-usage/summary", {
          params: { query: { from_ms: from, to_ms: to } },
        }),
      ),
    placeholderData: keepPreviousData,
  });
}

export function useAccountUsage() {
  return useQuery({
    queryKey: queryKeys.accountUsage,
    queryFn: async () => unwrap(await api.GET("/admin/account/usage")),
    refetchInterval: ACCOUNT_REFRESH_MS,
  });
}

export function useQuotaStatus() {
  return useQuery({
    queryKey: queryKeys.quotaStatus,
    queryFn: async () => unwrap(await api.GET("/admin/quota/status")),
    refetchInterval: ACCOUNT_REFRESH_MS,
  });
}

/** Virtual API keys (`keys.manage`). Pass `enabled: false` to skip the fetch. */
export function useKeys(enabled = true) {
  return useQuery({
    queryKey: queryKeys.keys,
    queryFn: async () => unwrap(await api.GET("/admin/keys")),
    enabled,
  });
}

/** A mutation that refetches `queryKey` once it succeeds. */
function useRefetchingMutation<TVariables, TData>(
  queryKey: readonly string[],
  mutationFn: (variables: TVariables) => Promise<TData>,
) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn,
    onSuccess: () => queryClient.invalidateQueries({ queryKey }),
  });
}

export const useCreateKey = () =>
  useRefetchingMutation(
    queryKeys.keys,
    async (body: Schemas["CreateApiKeyRequest"]) =>
      unwrap(await api.POST("/admin/keys", { body })),
  );

export const useRevokeKey = () =>
  useRefetchingMutation(queryKeys.keys, async (id: number) =>
    unwrap(await api.DELETE("/admin/keys/{id}", { params: { path: { id } } })),
  );

export function useUsers() {
  return useQuery({
    queryKey: queryKeys.users,
    queryFn: async () => unwrap(await api.GET("/admin/users")),
  });
}

export const useCreateUser = () =>
  useRefetchingMutation(
    queryKeys.users,
    async (body: Schemas["CreateUserRequest"]) =>
      unwrap(await api.POST("/admin/users", { body })),
  );

export const useUpdateUser = () =>
  useRefetchingMutation(
    queryKeys.users,
    async ({ id, body }: { id: number; body: Schemas["UpdateUserRequest"] }) =>
      unwrap(
        await api.PUT("/admin/users/{id}", { params: { path: { id } }, body }),
      ),
  );

/** Roles (`users.manage`). Pass `enabled: false` to skip the fetch. */
export function useRoles(enabled = true) {
  return useQuery({
    queryKey: queryKeys.roles,
    queryFn: async () => unwrap(await api.GET("/admin/roles")),
    enabled,
  });
}

export const useCreateRole = () =>
  useRefetchingMutation(queryKeys.roles, async (body: Schemas["RoleRequest"]) =>
    unwrap(await api.POST("/admin/roles", { body })),
  );

export const useUpdateRole = () =>
  useRefetchingMutation(
    queryKeys.roles,
    async ({ id, body }: { id: number; body: Schemas["RoleRequest"] }) =>
      unwrap(
        await api.PUT("/admin/roles/{id}", { params: { path: { id } }, body }),
      ),
  );

export const useDeleteRole = () =>
  useRefetchingMutation(queryKeys.roles, async (id: number) =>
    unwrap(await api.DELETE("/admin/roles/{id}", { params: { path: { id } } })),
  );

/** The permission catalogue (`GET /admin/permissions`). */
export function usePermissionCatalogue() {
  return useQuery({
    queryKey: queryKeys.permissions,
    queryFn: async () => unwrap(await api.GET("/admin/permissions")).names,
    staleTime: Number.POSITIVE_INFINITY,
  });
}
