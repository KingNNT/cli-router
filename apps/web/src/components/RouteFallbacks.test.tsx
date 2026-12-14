import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import { RouteError, RoutePending } from "./RouteFallbacks";

it("shows a loading indicator", () => {
  render(<RoutePending />);
  expect(screen.getByRole("status")).toHaveTextContent("Loading");
});

it("shows a chunk-load failure with a reload button", async () => {
  const onReload = vi.fn();
  render(
    <RouteError
      error={new Error("Failed to fetch dynamically imported module")}
      onReload={onReload}
    />,
  );
  expect(screen.getByRole("alert")).toHaveTextContent(
    "Failed to fetch dynamically imported module",
  );
  await userEvent.click(screen.getByRole("button", { name: "Reload" }));
  expect(onReload).toHaveBeenCalledOnce();
});
