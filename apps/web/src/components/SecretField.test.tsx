import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SecretField } from "./SecretField";

function setClipboard(clipboard: unknown) {
  Object.defineProperty(navigator, "clipboard", {
    value: clipboard,
    configurable: true,
  });
}

const copyButton = () =>
  screen.getByRole("button", { name: "Copy secret for p" });

describe("SecretField", () => {
  afterEach(() => setClipboard(undefined));

  it("copies the masked secret without putting it in the DOM", async () => {
    const writeText = vi.fn(() => Promise.resolve());
    setClipboard({ writeText });
    const { container } = render(
      <SecretField value="sk-hidden-value" label="secret for p" />,
    );

    fireEvent.click(copyButton());

    expect(await screen.findByText("Copied")).toBeInTheDocument();
    expect(writeText).toHaveBeenCalledWith("sk-hidden-value");
    expect(container.innerHTML).not.toContain("sk-hidden-value");
  });

  it("shows Copy failed when the clipboard rejects", async () => {
    setClipboard({
      writeText: vi.fn(() => Promise.reject(new Error("denied"))),
    });
    render(<SecretField value="sk-hidden-value" label="secret for p" />);

    fireEvent.click(copyButton());

    expect(await screen.findByText("Copy failed")).toBeInTheDocument();
  });

  it("shows Copy failed when there is no clipboard", async () => {
    setClipboard(undefined);
    render(<SecretField value="sk-hidden-value" label="secret for p" />);

    fireEvent.click(copyButton());

    expect(await screen.findByText("Copy failed")).toBeInTheDocument();
  });
});
