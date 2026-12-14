import { Outlet } from "@tanstack/react-router";
import { Sidebar } from "./Sidebar";

export function RootLayout() {
  return (
    <div className="flex min-h-screen bg-background text-foreground">
      <Sidebar />
      <main className="min-w-0 flex-1 p-6">
        <Outlet />
      </main>
    </div>
  );
}
