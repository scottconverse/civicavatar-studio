import { beforeEach, describe, expect, it } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import App from "./App";
import {
  enginesFixture,
  hardwareFixture,
  setupChecksFixture,
  setupPlanFixture,
} from "./test/fixtures";
import { json, mockFetch } from "./test/mockApi";

const newerRelease = {
  enabled: true,
  current: "1.0.0",
  latest: "v9.9.9",
  newer: true,
  url: "https://github.com/x/y/releases/tag/v9.9.9",
  checked_at: "2026-12-10T00:00:00Z",
  error: null,
};

describe("App", () => {
  beforeEach(() => {
    window.history.replaceState(null, "", window.location.pathname);
    localStorage.clear();
    document.documentElement.style.fontSize = "";
    mockFetch({
      "GET /api/profiles": () => json([]),
      "GET /api/engines": () => json(enginesFixture),
      "GET /api/settings": () => json({ update_check: false }),
      // Nothing missing: the app keeps its default page.
      "GET /api/setup/plan": () =>
        json({ running: false, items: [], total_bytes: 0, done_bytes: 0 }),
    });
  });

  it("opens on Setup on a first run with required parts missing", async () => {
    mockFetch({
      "GET /api/profiles": () => json([]),
      "GET /api/engines": () => json(enginesFixture),
      "GET /api/settings": () => json({ update_check: false }),
      "GET /api/hardware": () => json(hardwareFixture),
      "GET /api/setup/checks": () => json(setupChecksFixture),
      "GET /api/setup/plan": () => json(setupPlanFixture),
    });
    render(<App />);
    expect(
      await screen.findByRole("checkbox", { name: "Check for new versions" }),
    ).toBeInTheDocument();
  });

  it("honors an explicit Engines link even when Setup has pending items", async () => {
    window.history.replaceState(null, "", "#engines");
    mockFetch({
      "GET /api/engines": () => json(enginesFixture),
      "GET /api/settings": () => json({ update_check: false }),
      "GET /api/setup/plan": () => json(setupPlanFixture),
    });
    render(<App />);
    expect(await screen.findByRole("heading", { name: "Engines" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Engines" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("link", { name: "Back to Studio" })).toHaveAttribute("href", "/");
  });

  it("shows the version the server reports in /api/health", async () => {
    mockFetch({
      "GET /api/profiles": () => json([]),
      "GET /api/engines": () => json(enginesFixture),
      "GET /api/settings": () => json({ update_check: false }),
      "GET /api/setup/plan": () =>
        json({ running: false, items: [], total_bytes: 0, done_bytes: 0 }),
      "GET /api/health": () => json({ status: "ok", version: "9.8.7" }),
    });
    render(<App />);
    expect(await screen.findByText("v9.8.7")).toBeInTheDocument();
  });

  it("has the pages as tabs, with Make a video first", async () => {
    render(<App />);
    expect(screen.getByRole("button", { name: "Make a video" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Engines" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sign-ins" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Setup" })).toBeInTheDocument();
  });

  it("changes the text size and saves it", async () => {
    const user = userEvent.setup();
    render(<App />);
    expect(document.documentElement.style.fontSize).toBe("20px");
    await user.click(screen.getByRole("button", { name: "Bigger text" }));
    expect(document.documentElement.style.fontSize).toBe("22px");
    expect(localStorage.getItem("civicavatar-text-size")).toBe("22");
    await user.click(screen.getByRole("button", { name: "Smaller text" }));
    expect(document.documentElement.style.fontSize).toBe("20px");
    expect(localStorage.getItem("civicavatar-text-size")).toBe("20");
  });

  it("uses the saved text size on load", () => {
    localStorage.setItem("civicavatar-text-size", "24");
    render(<App />);
    expect(document.documentElement.style.fontSize).toBe("24px");
  });

  it("shows the update banner for a newer release and hides it when dismissed", async () => {
    const user = userEvent.setup();
    mockFetch({
      "GET /api/profiles": () => json([]),
      "GET /api/engines": () => json(enginesFixture),
      "GET /api/settings": () => json({ update_check: true }),
      "GET /api/update": () =>
        json({
          enabled: true,
          current: "1.0.0",
          latest: "v9.9.9",
          newer: true,
          url: "https://github.com/x/y/releases/tag/v9.9.9",
          checked_at: "2026-12-10T00:00:00Z",
          error: null,
        }),
    });
    render(<App />);
    expect(
      await screen.findByText("CivicAvatar v9.9.9 is out. You have 1.0.0."),
    ).toBeInTheDocument();
    const link = screen.getByRole("link", { name: "See what's new" });
    expect(link).toHaveAttribute("target", "_blank");
    expect(link).toHaveAttribute("rel", "noopener noreferrer");

    await user.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByText(/CivicAvatar v9.9.9 is out/)).not.toBeInTheDocument();
    expect(localStorage.getItem("civicavatar-update-dismissed")).toBe("v9.9.9");
  });

  it("shows the banner after turning the check on in Setup and checking now", async () => {
    const user = userEvent.setup();
    mockFetch({
      "GET /api/profiles": () => json([]),
      "GET /api/engines": () => json(enginesFixture),
      "GET /api/hardware": () => json(hardwareFixture),
      "GET /api/settings": () => json({ update_check: false }),
      "PUT /api/settings": () => json({ update_check: true }),
      "GET /api/update": () => json(newerRelease),
      "GET /api/update?force=1": () => json(newerRelease),
    });
    render(<App />);
    await user.click(await screen.findByRole("button", { name: "Setup" }));
    await user.click(await screen.findByRole("checkbox", { name: "Check for new versions" }));
    await user.click(await screen.findByRole("button", { name: "Check now" }));
    // Both the Setup result line and the banner show the newest version.
    expect(
      (await screen.findAllByText("CivicAvatar v9.9.9 is out. You have 1.0.0.")).length,
    ).toBeGreaterThan(1);
    expect(screen.getByRole("status")).toHaveTextContent("CivicAvatar v9.9.9 is out");
  });

  it("clears the banner when the check is turned off in Setup", async () => {
    const user = userEvent.setup();
    mockFetch({
      "GET /api/profiles": () => json([]),
      "GET /api/engines": () => json(enginesFixture),
      "GET /api/hardware": () => json(hardwareFixture),
      "GET /api/settings": () => json({ update_check: true }),
      "PUT /api/settings": () => json({ update_check: false }),
      "GET /api/update": () => json(newerRelease),
    });
    render(<App />);
    expect(
      await screen.findByText("CivicAvatar v9.9.9 is out. You have 1.0.0."),
    ).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Setup" }));
    const checkbox = await screen.findByRole("checkbox", { name: "Check for new versions" });
    expect(checkbox).toBeChecked();
    await user.click(checkbox);
    await waitFor(() =>
      expect(screen.queryByText(/is out\. You have/)).not.toBeInTheDocument(),
    );
  });

  it("does not ask for an update when the check is off", async () => {
    const { calls } = mockFetch({
      "GET /api/profiles": () => json([]),
      "GET /api/engines": () => json(enginesFixture),
      "GET /api/settings": () => json({ update_check: false }),
    });
    render(<App />);
    await screen.findByRole("button", { name: "Setup" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(calls.some((c) => c.url.startsWith("/api/update"))).toBe(false);
    expect(screen.queryByText(/is out\. You have/)).not.toBeInTheDocument();
  });
});
