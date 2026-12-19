import { useNavigate, useSearch } from "@tanstack/react-router";
import { Route } from "lucide-react";
import { type FormEvent, useState } from "react";
import { errorText, hasStatus } from "@/api/errors";
import { safeRedirect, useLogin } from "@/auth/session";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";

function loginErrorText(error: unknown): string {
  if (hasStatus(error, 401)) return "Wrong username or password";
  if (hasStatus(error, 429)) return "Too many attempts, try again later";
  return errorText(error);
}

export function LoginScreen() {
  const { redirect } = useSearch({ from: "/login" });
  const navigate = useNavigate();
  const login = useLogin();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");

  const submit = (e: FormEvent) => {
    e.preventDefault();
    login.mutate(
      { username, password },
      {
        onSuccess: () =>
          void navigate({ href: safeRedirect(redirect), replace: true }),
      },
    );
  };

  return (
    <main className="flex min-h-svh items-center justify-center p-4">
      <Card className="w-full max-w-sm">
        <CardHeader>
          <CardTitle className="flex items-center gap-2">
            <Route className="size-4" aria-hidden />
            llm-hub
          </CardTitle>
          <CardDescription>Sign in to manage the proxy.</CardDescription>
        </CardHeader>
        <CardContent>
          <form className="space-y-4" onSubmit={submit}>
            <div className="space-y-2">
              <Label htmlFor="login-username">Username</Label>
              <Input
                id="login-username"
                autoComplete="username"
                autoFocus
                required
                value={username}
                onChange={(e) => setUsername(e.target.value)}
              />
            </div>
            <div className="space-y-2">
              <Label htmlFor="login-password">Password</Label>
              <Input
                id="login-password"
                type="password"
                autoComplete="current-password"
                required
                value={password}
                onChange={(e) => setPassword(e.target.value)}
              />
            </div>
            {login.error && (
              <Alert variant="destructive">
                <AlertDescription>
                  {loginErrorText(login.error)}
                </AlertDescription>
              </Alert>
            )}
            <Button type="submit" className="w-full" disabled={login.isPending}>
              Sign in
            </Button>
          </form>
        </CardContent>
      </Card>
    </main>
  );
}
