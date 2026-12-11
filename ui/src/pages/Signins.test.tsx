import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import SigninsPage from "./Signins";
import { signinsFixture } from "../test/fixtures";
import { json, mockFetch } from "../test/mockApi";

describe("Sign-ins page", () => {
  beforeEach(() => {
    mockFetch({
      "GET /api/signins": () => json(signinsFixture),
    });
  });

  it("lists each cloud Writer with installed state and its sign-in command", async () => {
    render(<SigninsPage />);
    expect(await screen.findByText("Claude Code")).toBeInTheDocument();
    expect(screen.getByText("Optional. CivicAvatar works without any of these.")).toBeInTheDocument();

    const claude = screen.getByText("Claude Code").closest("li");
    const agy = screen.getByText("Antigravity CLI").closest("li");
    if (claude === null || agy === null) {
      throw new Error("Sign-in rows not found");
    }
    expect(within(claude).getByText("Installed")).toBeInTheDocument();
    expect(within(agy).getByText("Not installed")).toBeInTheDocument();
    expect(within(claude).getByLabelText("Sign in with this command")).toHaveValue("claude");
    expect(within(agy).getByLabelText("Sign in with this command")).toHaveValue("agy");
  });

  it("shows the Ollama Cloud sign-in state", async () => {
    render(<SigninsPage />);
    const row = (await screen.findByText("Ollama Cloud")).closest("li");
    if (row === null) {
      throw new Error("No Ollama Cloud row");
    }
    expect(within(row).getByText("Installed and signed in")).toBeInTheDocument();
    expect(within(row).getByLabelText("Sign in with this command")).toHaveValue(
      "ollama signin",
    );
  });

  it("copies the sign-in command", async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    render(<SigninsPage />);
    const row = (await screen.findByText("Codex")).closest("li");
    if (row === null) {
      throw new Error("No Codex row");
    }
    await user.click(within(row).getByRole("button", { name: "Copy" }));
    expect(writeText).toHaveBeenCalledWith("codex login");
    expect(within(row).getByText("Copied.")).toBeInTheDocument();
  });

  it("never shows a key form", async () => {
    render(<SigninsPage />);
    await screen.findByText("Claude Code");
    expect(screen.queryByLabelText("Key")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Save/ })).not.toBeInTheDocument();
  });
});
