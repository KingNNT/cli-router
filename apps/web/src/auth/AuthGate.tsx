import { useRouter } from "@tanstack/react-router";
import { useEffect } from "react";
import { hasStatus } from "@/api/errors";
import { ErrorBanner } from "@/components/ErrorBanner";
import { PageSkeleton } from "@/components/PageSkeleton";
import { RootLayout } from "@/components/RootLayout";
import { goToLogin, useMe } from "./session";

/** Renders the app only for a signed-in user; otherwise goes to `/login`. */
export function AuthGate() {
  const router = useRouter();
  const { data, error, refetch } = useMe();
  const signedOut = hasStatus(error, 401);

  useEffect(() => {
    if (signedOut) goToLogin(router);
  }, [signedOut, router]);

  if (data) return <RootLayout />;
  if (error && !signedOut) {
    return (
      <div className="mx-auto max-w-md p-8">
        <ErrorBanner error={error} onRetry={() => void refetch()} />
      </div>
    );
  }
  return (
    <div className="mx-auto max-w-md p-8">
      <PageSkeleton rows={1} />
    </div>
  );
}
