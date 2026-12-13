import { FlaskConical, Pencil, Plus, Server, Trash2 } from "lucide-react";
import { useState } from "react";
import {
  useConfig,
  useCreateProvider,
  useDeleteProvider,
  useProviderKinds,
  useUpdateProvider,
} from "@/api/queries";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { ErrorBanner } from "@/components/ErrorBanner";
import { ListEmpty } from "@/components/ListEmpty";
import { OptionSelect } from "@/components/OptionSelect";
import { PageHeader } from "@/components/PageHeader";
import { PageSkeleton } from "@/components/PageSkeleton";
import { SecretField } from "@/components/SecretField";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { ProviderForm, type ProviderFormResult } from "./ProviderForm";
import {
  blankAuth,
  PROVIDER_MODES,
  type ProviderKindInfo,
  type ProviderMode,
  type ProviderPayload,
  providerMode,
} from "./providerModel";
import { SignInAction } from "./SignInAction";
import {
  TestProviderDialog,
  type TestProviderResponse,
  testSummary,
} from "./TestProviderDialog";

type FormTarget = { mode: "create" } | { mode: "edit"; name: string } | null;

export function ProvidersScreen() {
  const config = useConfig();
  const kindsQuery = useProviderKinds();
  const create = useCreateProvider();
  const update = useUpdateProvider();
  const setMode = useUpdateProvider();
  const remove = useDeleteProvider();

  const [formTarget, setFormTarget] = useState<FormTarget>(null);
  const [testTarget, setTestTarget] = useState<string | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<string | null>(null);
  const [lastTests, setLastTests] = useState<
    Record<string, TestProviderResponse>
  >({});

  const providers = config.data?.providers ?? [];
  const kinds = kindsQuery.data?.kinds ?? [];
  const kindOf = (p: ProviderPayload) => kinds.find((k) => k.kind === p.kind);
  const editing =
    formTarget?.mode === "edit"
      ? providers.find((p) => p.name === formTarget.name)
      : undefined;
  const formMutation = formTarget?.mode === "edit" ? update : create;

  const openForm = (target: Exclude<FormTarget, null>) => {
    create.reset();
    update.reset();
    setFormTarget(target);
  };

  const save = ({ provider, keepStoredAuth }: ProviderFormResult) => {
    const close = { onSuccess: () => setFormTarget(null) };
    if (formTarget?.mode === "edit") {
      update.mutate(
        {
          name: formTarget.name,
          body: { provider, keep_stored_auth: keepStoredAuth },
        },
        close,
      );
    } else {
      create.mutate(provider, close);
    }
  };

  const changeMode = (p: ProviderPayload, mode: ProviderMode) =>
    setMode.mutate({
      name: p.name,
      body: {
        provider: {
          ...p,
          auth: p.auth && blankAuth(p.auth),
          mode,
          enabled: mode !== "disabled",
        },
        keep_stored_auth: true,
      },
    });

  const confirmDelete = () => {
    if (deleteTarget === null) return;
    remove.mutate(deleteTarget, { onSuccess: () => setDeleteTarget(null) });
  };

  const loadError = config.error ?? kindsQuery.error;
  const testing = providers.find((p) => p.name === testTarget);

  return (
    <div className="space-y-6">
      <PageHeader
        title="Providers"
        description="Upstream accounts the proxy can send requests to. Mode controls whether a provider takes traffic, is only monitored, or is off."
        actions={
          <Button
            disabled={kinds.length === 0}
            onClick={() => openForm({ mode: "create" })}
          >
            <Plus aria-hidden />
            Add provider
          </Button>
        }
      />

      {loadError && (
        <ErrorBanner
          error={loadError}
          onRetry={() => {
            void config.refetch();
            void kindsQuery.refetch();
          }}
        />
      )}
      {setMode.isError && (
        <ErrorBanner error={setMode.error} title="Mode not changed" />
      )}

      {config.isPending && !loadError && <PageSkeleton rows={2} />}

      {config.data && providers.length === 0 && (
        <ListEmpty
          icon={Server}
          title="No providers yet"
          description="Add one to start routing requests."
        />
      )}

      {providers.length > 0 && (
        <Card className="py-0">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Name</TableHead>
                <TableHead>Kind</TableHead>
                <TableHead>Mode</TableHead>
                <TableHead>Auth</TableHead>
                <TableHead>Last test</TableHead>
                <TableHead className="text-right">Actions</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {providers.map((p) => (
                <ProviderRow
                  key={p.name}
                  provider={p}
                  kind={kindOf(p)}
                  lastTest={lastTests[p.name]}
                  modeBusy={setMode.isPending}
                  onMode={(mode) => changeMode(p, mode)}
                  onEdit={() => openForm({ mode: "edit", name: p.name })}
                  onTest={() => setTestTarget(p.name)}
                  onDelete={() => {
                    remove.reset();
                    setDeleteTarget(p.name);
                  }}
                />
              ))}
            </TableBody>
          </Table>
        </Card>
      )}

      <Dialog
        open={formTarget !== null}
        onOpenChange={(open) => !open && setFormTarget(null)}
      >
        {formTarget && kinds.length > 0 && (
          <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
            <DialogHeader>
              <DialogTitle>
                {editing ? `Edit ${editing.name}` : "Add provider"}
              </DialogTitle>
              <DialogDescription>
                Fields follow the selected kind. Changes apply on save.
              </DialogDescription>
            </DialogHeader>
            <ProviderForm
              key={formTarget.mode === "edit" ? formTarget.name : "new"}
              kinds={kinds}
              providerNames={providers.map((p) => p.name)}
              stored={editing}
              pending={formMutation.isPending}
              error={formMutation.error}
              onSubmit={save}
              onCancel={() => setFormTarget(null)}
            />
          </DialogContent>
        )}
      </Dialog>

      {testing && (
        <TestProviderDialog
          providerName={testing.name}
          suggestedModel={kindOf(testing)?.suggested_test_model}
          onOpenChange={(open) => !open && setTestTarget(null)}
          onResult={(result) =>
            setLastTests((t) => ({ ...t, [testing.name]: result }))
          }
        />
      )}

      <ConfirmDialog
        open={deleteTarget !== null}
        onOpenChange={(open) => !open && setDeleteTarget(null)}
        title={`Delete provider ${deleteTarget ?? ""}?`}
        description="The proxy stops using it immediately. This can't be undone."
        confirmLabel="Delete"
        destructive
        pending={remove.isPending}
        error={remove.error}
        onConfirm={confirmDelete}
      />
    </div>
  );
}

const MODE_LABELS: Record<ProviderMode, string> = {
  enabled: "Enabled",
  monitor: "Monitor",
  disabled: "Disabled",
};

type ProviderRowProps = {
  provider: ProviderPayload;
  kind: ProviderKindInfo | undefined;
  lastTest: TestProviderResponse | undefined;
  modeBusy: boolean;
  onMode: (mode: ProviderMode) => void;
  onEdit: () => void;
  onTest: () => void;
  onDelete: () => void;
};

function ProviderRow({
  provider: p,
  kind,
  lastTest,
  modeBusy,
  onMode,
  onEdit,
  onTest,
  onDelete,
}: ProviderRowProps) {
  return (
    <TableRow>
      <TableCell className="font-medium">{p.name}</TableCell>
      <TableCell>{kind?.label ?? p.kind}</TableCell>
      <TableCell>
        <OptionSelect
          size="sm"
          className="w-32"
          label={`Mode for ${p.name}`}
          value={providerMode(p)}
          disabled={modeBusy}
          options={PROVIDER_MODES.map((m) => ({
            value: m,
            label: MODE_LABELS[m],
          }))}
          onChange={(m) => onMode(m as ProviderMode)}
        />
      </TableCell>
      <TableCell>
        <AuthSummary provider={p} />
      </TableCell>
      <TableCell>
        {lastTest ? (
          <Badge variant={lastTest.success ? "secondary" : "destructive"}>
            {testSummary(lastTest)}
          </Badge>
        ) : (
          <span className="text-muted-foreground">—</span>
        )}
      </TableCell>
      <TableCell>
        <div className="flex justify-end gap-1">
          <Button size="sm" variant="ghost" onClick={onTest}>
            <FlaskConical aria-hidden />
            <span className="sr-only">Test {p.name}</span>
          </Button>
          {kind?.login_flow && (
            <SignInAction provider={p} loginFlow={kind.login_flow} />
          )}
          <Button size="sm" variant="ghost" onClick={onEdit}>
            <Pencil aria-hidden />
            <span className="sr-only">Edit {p.name}</span>
          </Button>
          <Button size="sm" variant="ghost" onClick={onDelete}>
            <Trash2 aria-hidden />
            <span className="sr-only">Delete {p.name}</span>
          </Button>
        </div>
      </TableCell>
    </TableRow>
  );
}

function AuthSummary({ provider }: { provider: ProviderPayload }) {
  const auth = provider.auth ?? { type: "passthrough" as const };
  switch (auth.type) {
    case "api_key":
    case "bearer":
      return (
        <span className="inline-flex items-center gap-2">
          <Badge variant="outline">{auth.type}</Badge>
          <SecretField
            value={auth.value}
            label={`secret for ${provider.name}`}
          />
        </span>
      );
    case "anthropic_oauth":
    case "openai_oauth":
      return (
        <span className="inline-flex items-center gap-2">
          <Badge variant="outline">{auth.type}</Badge>
          <span className="text-muted-foreground text-xs">
            {auth.access_token ? "signed in" : "not signed in"}
          </span>
        </span>
      );
    default:
      return <Badge variant="outline">{auth.type}</Badge>;
  }
}
