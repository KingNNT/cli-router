import { Plus } from "lucide-react";
import { type FormEvent, useState } from "react";
import {
  useCreateRole,
  useCreateUser,
  useDeleteRole,
  usePermissionCatalogue,
  useRoles,
  useUpdateRole,
  useUpdateUser,
  useUsers,
} from "@/api/queries";
import type { components } from "@/api/schema";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { ErrorBanner } from "@/components/ErrorBanner";
import { PageHeader } from "@/components/PageHeader";
import { PageSkeleton } from "@/components/PageSkeleton";
import { CheckList, PermissionPicker } from "@/components/PermissionPicker";
import { SectionCard } from "@/components/SectionCard";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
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
type User = Schemas["UserPayload"];
type Role = Schemas["RolePayload"];

/** The role the server refuses to delete. */
const ADMIN_ROLE = "admin";
const MIN_PASSWORD = 8;

function Names({ names }: { names: string[] }) {
  if (names.length === 0)
    return <span className="text-muted-foreground">-</span>;
  return (
    <div className="flex flex-wrap gap-1">
      {names.map((n) => (
        <Badge key={n} variant="outline" className="font-mono text-xs">
          {n}
        </Badge>
      ))}
    </div>
  );
}

function PasswordField({
  id,
  label,
  value,
  onChange,
}: {
  id: string;
  label: string;
  value: string;
  onChange: (v: string) => void;
}) {
  return (
    <div className="space-y-2">
      <Label htmlFor={id}>{label}</Label>
      <Input
        id={id}
        type="password"
        autoComplete="new-password"
        minLength={MIN_PASSWORD}
        required
        value={value}
        onChange={(e) => onChange(e.target.value)}
      />
      <p className="text-muted-foreground text-xs">
        At least {MIN_PASSWORD} characters.
      </p>
    </div>
  );
}

type UserTarget =
  | { mode: "create" }
  | { mode: "access"; user: User }
  | { mode: "password"; user: User }
  | null;

function UserDialog({
  target,
  onClose,
  roleNames,
  catalogue,
}: {
  target: Exclude<UserTarget, null>;
  onClose: () => void;
  roleNames: string[];
  catalogue: string[];
}) {
  const create = useCreateUser();
  const update = useUpdateUser();
  const existing = target.mode === "create" ? null : target.user;
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [roles, setRoles] = useState<string[]>(existing?.roles ?? []);
  const [permissions, setPermissions] = useState<string[]>(
    existing?.permissions ?? [],
  );
  const error = create.error ?? update.error;
  const pending = create.isPending || update.isPending;

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const done = { onSuccess: onClose };
    if (target.mode === "create") {
      create.mutate(
        { username: username.trim(), password, roles, permissions },
        done,
      );
    } else if (target.mode === "password") {
      update.mutate({ id: target.user.id, body: { password } }, done);
    } else {
      update.mutate({ id: target.user.id, body: { roles, permissions } }, done);
    }
  };

  const title =
    target.mode === "create"
      ? "Add user"
      : target.mode === "password"
        ? `Reset password for ${target.user.username}`
        : `Edit ${target.user.username}`;

  return (
    <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-lg">
      <DialogHeader>
        <DialogTitle>{title}</DialogTitle>
        <DialogDescription>
          {target.mode === "password"
            ? "The user signs in with the new password next time."
            : "Roles and direct permissions add up."}
        </DialogDescription>
      </DialogHeader>
      <form className="space-y-4" onSubmit={submit}>
        {target.mode === "create" && (
          <div className="space-y-2">
            <Label htmlFor="user-name">Username</Label>
            <Input
              id="user-name"
              required
              value={username}
              onChange={(e) => setUsername(e.target.value)}
            />
          </div>
        )}
        {target.mode !== "access" && (
          <PasswordField
            id="user-password"
            label={target.mode === "create" ? "Password" : "New password"}
            value={password}
            onChange={setPassword}
          />
        )}
        {target.mode !== "password" && (
          <>
            <CheckList
              legend="Roles"
              options={roleNames}
              value={roles}
              onChange={setRoles}
            />
            <PermissionPicker
              options={catalogue}
              value={permissions}
              onChange={setPermissions}
            />
          </>
        )}
        {error && <ErrorBanner error={error} title="Not saved" />}
        <DialogFooter>
          <Button type="submit" disabled={pending}>
            Save
          </Button>
        </DialogFooter>
      </form>
    </DialogContent>
  );
}

type RoleTarget = { mode: "create" } | { mode: "edit"; role: Role } | null;

function RoleDialog({
  target,
  onClose,
  catalogue,
}: {
  target: Exclude<RoleTarget, null>;
  onClose: () => void;
  catalogue: string[];
}) {
  const create = useCreateRole();
  const update = useUpdateRole();
  const existing = target.mode === "edit" ? target.role : null;
  const [name, setName] = useState(existing?.name ?? "");
  const [permissions, setPermissions] = useState<string[]>(
    existing?.permissions ?? [],
  );
  const error = create.error ?? update.error;
  const pending = create.isPending || update.isPending;

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const body = { name: name.trim(), permissions };
    const done = { onSuccess: onClose };
    if (target.mode === "edit") {
      update.mutate({ id: target.role.id, body }, done);
    } else {
      create.mutate(body, done);
    }
  };

  return (
    <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-lg">
      <DialogHeader>
        <DialogTitle>
          {existing ? `Edit role ${existing.name}` : "Add role"}
        </DialogTitle>
        <DialogDescription>
          Users with this role get these permissions.
        </DialogDescription>
      </DialogHeader>
      <form className="space-y-4" onSubmit={submit}>
        <div className="space-y-2">
          <Label htmlFor="role-name">Name</Label>
          <Input
            id="role-name"
            required
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
        </div>
        <PermissionPicker
          options={catalogue}
          value={permissions}
          onChange={setPermissions}
        />
        {error && <ErrorBanner error={error} title="Not saved" />}
        <DialogFooter>
          <Button type="submit" disabled={pending || !name.trim()}>
            Save
          </Button>
        </DialogFooter>
      </form>
    </DialogContent>
  );
}

function UsersSection({
  roleNames,
  catalogue,
}: {
  roleNames: string[];
  catalogue: string[];
}) {
  const { data, error, isPending, refetch } = useUsers();
  const update = useUpdateUser();
  const [target, setTarget] = useState<UserTarget>(null);

  return (
    <SectionCard
      title="Users"
      action={
        <Button size="sm" onClick={() => setTarget({ mode: "create" })}>
          <Plus aria-hidden />
          Add user
        </Button>
      }
    >
      {error && <ErrorBanner error={error} onRetry={() => void refetch()} />}
      {update.error && <ErrorBanner error={update.error} title="Not saved" />}
      {isPending && !error && <PageSkeleton rows={1} />}
      {data && (
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>Username</TableHead>
              <TableHead>Status</TableHead>
              <TableHead>Roles</TableHead>
              <TableHead>Permissions</TableHead>
              <TableHead>Last login</TableHead>
              <TableHead>
                <span className="sr-only">Actions</span>
              </TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {data.map((u) => (
              <TableRow key={u.id}>
                <TableCell className="font-medium">{u.username}</TableCell>
                <TableCell>
                  <Badge variant={u.is_active ? "secondary" : "outline"}>
                    {u.is_active ? "Active" : "Inactive"}
                  </Badge>
                </TableCell>
                <TableCell>
                  <Names names={u.roles} />
                </TableCell>
                <TableCell>
                  <Names names={u.permissions} />
                </TableCell>
                <TableCell className="whitespace-nowrap">
                  {u.last_login_at_ms == null
                    ? "Never"
                    : formatDateTime(u.last_login_at_ms)}
                </TableCell>
                <TableCell>
                  <div className="flex justify-end gap-1">
                    <Button
                      size="sm"
                      variant="outline"
                      onClick={() => setTarget({ mode: "access", user: u })}
                      aria-label={`Edit ${u.username}`}
                    >
                      Edit
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      onClick={() => setTarget({ mode: "password", user: u })}
                      aria-label={`Reset password for ${u.username}`}
                    >
                      Reset password
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={update.isPending}
                      aria-label={`${u.is_active ? "Deactivate" : "Activate"} ${u.username}`}
                      onClick={() =>
                        update.mutate({
                          id: u.id,
                          body: { is_active: !u.is_active },
                        })
                      }
                    >
                      {u.is_active ? "Deactivate" : "Activate"}
                    </Button>
                  </div>
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
      <Dialog
        open={target !== null}
        onOpenChange={(open) => !open && setTarget(null)}
      >
        {target && (
          <UserDialog
            key={
              target.mode === "create"
                ? "new"
                : `${target.mode}-${target.user.id}`
            }
            target={target}
            onClose={() => setTarget(null)}
            roleNames={roleNames}
            catalogue={catalogue}
          />
        )}
      </Dialog>
    </SectionCard>
  );
}

function RolesSection({
  roles,
  catalogue,
}: {
  roles: Role[];
  catalogue: string[];
}) {
  const remove = useDeleteRole();
  const [target, setTarget] = useState<RoleTarget>(null);
  const [deleting, setDeleting] = useState<Role | null>(null);

  return (
    <SectionCard
      title="Roles"
      action={
        <Button size="sm" onClick={() => setTarget({ mode: "create" })}>
          <Plus aria-hidden />
          Add role
        </Button>
      }
    >
      <Table>
        <TableHeader>
          <TableRow>
            <TableHead>Name</TableHead>
            <TableHead>Permissions</TableHead>
            <TableHead>
              <span className="sr-only">Actions</span>
            </TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {roles.map((role) => (
            <TableRow key={role.id}>
              <TableCell className="font-medium">{role.name}</TableCell>
              <TableCell>
                <Names names={role.permissions} />
              </TableCell>
              <TableCell>
                <div className="flex justify-end gap-1">
                  <Button
                    size="sm"
                    variant="outline"
                    aria-label={`Edit role ${role.name}`}
                    onClick={() => setTarget({ mode: "edit", role })}
                  >
                    Edit
                  </Button>
                  {role.name !== ADMIN_ROLE && (
                    <Button
                      size="sm"
                      variant="outline"
                      aria-label={`Delete role ${role.name}`}
                      onClick={() => {
                        remove.reset();
                        setDeleting(role);
                      }}
                    >
                      Delete
                    </Button>
                  )}
                </div>
              </TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
      <Dialog
        open={target !== null}
        onOpenChange={(open) => !open && setTarget(null)}
      >
        {target && (
          <RoleDialog
            key={target.mode === "edit" ? target.role.id : "new"}
            target={target}
            onClose={() => setTarget(null)}
            catalogue={catalogue}
          />
        )}
      </Dialog>
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        title={`Delete role ${deleting?.name ?? ""}?`}
        description="Users and keys with this role lose its permissions."
        confirmLabel="Delete"
        destructive
        pending={remove.isPending}
        error={remove.error}
        errorTitle="Not deleted"
        onConfirm={() => {
          if (deleting)
            remove.mutate(deleting.id, { onSuccess: () => setDeleting(null) });
        }}
      />
    </SectionCard>
  );
}

export function UsersScreen() {
  const roles = useRoles();
  const catalogue = usePermissionCatalogue();
  const roleList = roles.data ?? [];
  const names = catalogue.data ?? [];

  return (
    <div className="space-y-6">
      <PageHeader
        title="Users & Roles"
        description="Who can sign in, and what they can do."
      />
      <UsersSection roleNames={roleList.map((r) => r.name)} catalogue={names} />
      {roles.error && (
        <ErrorBanner error={roles.error} onRetry={() => void roles.refetch()} />
      )}
      {roles.isPending && !roles.error && <PageSkeleton rows={1} />}
      {roles.data && <RolesSection roles={roleList} catalogue={names} />}
    </div>
  );
}
