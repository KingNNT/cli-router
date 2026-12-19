import { KeyRound, Plus } from "lucide-react";
import { type FormEvent, useState } from "react";
import { useCreateKey, useKeys, useRevokeKey, useRoles } from "@/api/queries";
import type { components } from "@/api/schema";
import { useCan, useMe } from "@/auth/session";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CopyButton } from "@/components/CopyButton";
import { ErrorBanner } from "@/components/ErrorBanner";
import { ListEmpty } from "@/components/ListEmpty";
import { PageHeader } from "@/components/PageHeader";
import { PageSkeleton } from "@/components/PageSkeleton";
import { CheckList, PermissionPicker } from "@/components/PermissionPicker";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { formatDateTime } from "@/lib/format";

type Schemas = components["schemas"];
type Key = Schemas["ApiKeyPayload"];

const when = (ms?: number | null, none = "-") =>
  ms == null ? none : formatDateTime(ms);

function keyStatus(key: Key, now: number) {
  if (key.revoked_at_ms != null) return "Revoked";
  if (key.expires_at_ms != null && key.expires_at_ms <= now) return "Expired";
  return "Active";
}

/** End of the chosen local day, in epoch ms; undefined for no date. */
function expiryMs(date: string): number | undefined {
  if (!date) return undefined;
  const ms = new Date(`${date}T23:59:59`).getTime();
  return Number.isNaN(ms) ? undefined : ms;
}

function CreateKeyDialog({
  open,
  onOpenChange,
  onCreated,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCreated: (secret: string) => void;
}) {
  const { data: me } = useMe();
  const canListRoles = useCan("users.manage");
  const roles = useRoles(open && canListRoles);
  const create = useCreateKey();
  const [name, setName] = useState("");
  const [expires, setExpires] = useState("");
  const [roleNames, setRoleNames] = useState<string[]>([]);
  const [permissions, setPermissions] = useState<string[]>([]);

  const reset = () => {
    setName("");
    setExpires("");
    setRoleNames([]);
    setPermissions([]);
    create.reset();
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    create.mutate(
      {
        name: name.trim(),
        expires_at_ms: expiryMs(expires),
        roles: roleNames,
        permissions,
      },
      {
        onSuccess: ({ key }) => {
          reset();
          onCreated(key);
        },
      },
    );
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) reset();
        onOpenChange(next);
      }}
    >
      <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>Create key</DialogTitle>
          <DialogDescription>
            A key can only get permissions you hold yourself.
          </DialogDescription>
        </DialogHeader>
        <form className="space-y-4" onSubmit={submit}>
          <div className="space-y-2">
            <Label htmlFor="key-name">Name</Label>
            <Input
              id="key-name"
              required
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </div>
          <div className="space-y-2">
            <Label htmlFor="key-expires">Expires (optional)</Label>
            <Input
              id="key-expires"
              type="date"
              value={expires}
              onChange={(e) => setExpires(e.target.value)}
            />
          </div>
          {canListRoles && (
            <CheckList
              legend="Roles"
              options={(roles.data ?? []).map((r) => r.name)}
              value={roleNames}
              onChange={setRoleNames}
            />
          )}
          <PermissionPicker
            options={me?.permissions ?? []}
            value={permissions}
            onChange={setPermissions}
          />
          {create.error && (
            <ErrorBanner error={create.error} title="Not created" />
          )}
          <DialogFooter>
            <Button type="submit" disabled={!name.trim() || create.isPending}>
              Create
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function SecretDialog({
  secret,
  onClose,
}: {
  secret: string | null;
  onClose: () => void;
}) {
  return (
    <Dialog open={secret !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Key created</DialogTitle>
          <DialogDescription>This key is shown only once.</DialogDescription>
        </DialogHeader>
        {secret && (
          <div className="flex items-center gap-2">
            <code className="min-w-0 flex-1 break-all rounded-md bg-muted px-2 py-1.5 font-mono text-xs">
              {secret}
            </code>
            <CopyButton value={secret} label="Copy key" />
          </div>
        )}
        <DialogFooter>
          <Button onClick={onClose}>Done</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export function KeysScreen() {
  const { data, error, isPending, refetch } = useKeys();
  const revoke = useRevokeKey();
  const [creating, setCreating] = useState(false);
  const [secret, setSecret] = useState<string | null>(null);
  const [revoking, setRevoking] = useState<Key | null>(null);
  const now = Date.now();

  return (
    <div className="space-y-4">
      <PageHeader
        title="Keys"
        description="Virtual keys for /v1 requests."
        actions={
          <Button size="sm" onClick={() => setCreating(true)}>
            <Plus aria-hidden />
            Create key
          </Button>
        }
      />

      {error && <ErrorBanner error={error} onRetry={() => void refetch()} />}
      {isPending && !error && <PageSkeleton rows={2} />}

      {data && data.length === 0 && (
        <ListEmpty
          icon={KeyRound}
          title="No keys yet"
          description="Create one to call the proxy."
        />
      )}

      {data && data.length > 0 && (
        <Card className="py-0">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Name</TableHead>
                <TableHead>Prefix</TableHead>
                <TableHead>Created</TableHead>
                <TableHead>Last used</TableHead>
                <TableHead>Expires</TableHead>
                <TableHead>Status</TableHead>
                <TableHead>
                  <span className="sr-only">Actions</span>
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {data.map((key) => {
                const status = keyStatus(key, now);
                return (
                  <TableRow key={key.id}>
                    <TableCell className="font-medium">{key.name}</TableCell>
                    <TableCell className="font-mono text-xs">
                      sk-hub-{key.prefix}…
                    </TableCell>
                    <TableCell className="whitespace-nowrap">
                      {when(key.created_at_ms)}
                    </TableCell>
                    <TableCell className="whitespace-nowrap">
                      {when(key.last_used_at_ms, "Never")}
                    </TableCell>
                    <TableCell className="whitespace-nowrap">
                      {when(key.expires_at_ms, "Never")}
                    </TableCell>
                    <TableCell>
                      <Badge
                        variant={status === "Active" ? "secondary" : "outline"}
                      >
                        {status}
                      </Badge>
                    </TableCell>
                    <TableCell className="text-right">
                      {key.revoked_at_ms == null && (
                        <Button
                          size="sm"
                          variant="outline"
                          aria-label={`Revoke ${key.name}`}
                          onClick={() => {
                            revoke.reset();
                            setRevoking(key);
                          }}
                        >
                          Revoke
                        </Button>
                      )}
                    </TableCell>
                  </TableRow>
                );
              })}
            </TableBody>
          </Table>
        </Card>
      )}

      <CreateKeyDialog
        open={creating}
        onOpenChange={setCreating}
        onCreated={(key) => {
          setCreating(false);
          setSecret(key);
        }}
      />
      <SecretDialog secret={secret} onClose={() => setSecret(null)} />
      <ConfirmDialog
        open={revoking !== null}
        onOpenChange={(open) => !open && setRevoking(null)}
        title={`Revoke ${revoking?.name ?? "key"}?`}
        description="Requests with this key stop working right away."
        confirmLabel="Revoke"
        destructive
        pending={revoke.isPending}
        error={revoke.error}
        errorTitle="Not revoked"
        onConfirm={() => {
          if (revoking)
            revoke.mutate(revoking.id, { onSuccess: () => setRevoking(null) });
        }}
      />
    </div>
  );
}
