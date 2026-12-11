import { useState } from "react";
import { describe, expect, it } from "vitest";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import SetupPage from "./Setup";
import type { UpdateInfo } from "../api";
import {
  enginesFixture,
  hardwareFixture,
  setupChecksFixture,
  setupPlanFixture,
} from "../test/fixtures";
import { json, mockFetch } from "../test/mockApi";

// The app shell owns the setting and the update result; stand in for it.
function SetupHarness({ initialOn = false }: { initialOn?: boolean }) {
  const [on, setOn] = useState(initialOn);
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  return (
    <SetupPage
      updateCheckOn={on}
      update={update}
      onUpdateCheckChange={setOn}
      onUpdate={setUpdate}
    />
  );
}

describe("Setup page", () => {
  it("shows the hardware, the services and every engine", async () => {
    mockFetch({
      "GET /api/hardware": () => json(hardwareFixture),
      "GET /api/setup/checks": () => json(setupChecksFixture),
      "GET /api/setup/plan": () => json(setupPlanFixture),
      "GET /api/engines": () => json(enginesFixture),
      "GET /api/settings": () => json({ update_check: false }),
    });
    render(<SetupHarness />);

    expect(await screen.findByText("AMD Ryzen 9 7950X")).toBeInTheDocument();
    expect(screen.getAllByText("Windows").length).toBeGreaterThan(0);
    expect(screen.getByText("128 GB")).toBeInTheDocument();
    expect(screen.getByText(/AMD Radeon AI PRO R9700/)).toBeInTheDocument();
    expect(screen.getByText(/32 GB/)).toBeInTheDocument();
    expect(screen.getByText(/shared memory/)).toBeInTheDocument();

    const services = screen.getByRole("list", { name: "Services" });
    expect(within(services).getByText("Gufo")).toBeInTheDocument();
    expect(within(services).getByText("Ollama")).toBeInTheDocument();
    expect(within(services).getByText("FlashHead")).toBeInTheDocument();
    expect(within(services).getAllByText("Ready")).toHaveLength(2);
    expect(within(services).getByText("Not found")).toBeInTheDocument();

    expect(screen.getByText("Ollama on this PC")).toBeInTheDocument();
    expect(screen.getByText("Antigravity CLI")).toBeInTheDocument();
    expect(screen.getByText("Coming later")).toBeInTheDocument();
    // Job names are shown as words people know.
    expect(screen.getAllByText("Writer").length).toBeGreaterThan(0);
    expect(screen.getAllByText("Voice").length).toBeGreaterThan(0);
    expect(screen.getAllByText("Face").length).toBeGreaterThan(0);
    expect(screen.getAllByText("Ears").length).toBeGreaterThan(0);
    expect(screen.queryByText("writer")).not.toBeInTheDocument();
  });

  it("checks again when the button is clicked", async () => {
    const user = userEvent.setup();
    const { calls } = mockFetch({
      "GET /api/hardware": () => json(hardwareFixture),
      "GET /api/setup/checks": () => json(setupChecksFixture),
      "GET /api/setup/plan": () => json(setupPlanFixture),
      "GET /api/engines": () => json(enginesFixture),
      "GET /api/settings": () => json({ update_check: false }),
    });
    render(<SetupHarness />);
    await screen.findByText("AMD Ryzen 9 7950X");
    const before = calls.length;
    await user.click(screen.getByRole("button", { name: "Check again" }));
    await screen.findByText("AMD Ryzen 9 7950X");
    expect(calls.length).toBeGreaterThan(before);
  });

  it("saves the update checkbox through PUT /api/settings", async () => {
    const user = userEvent.setup();
    const { calls } = mockFetch({
      "GET /api/hardware": () => json(hardwareFixture),
      "GET /api/setup/checks": () => json(setupChecksFixture),
      "GET /api/setup/plan": () => json(setupPlanFixture),
      "GET /api/engines": () => json(enginesFixture),
      "GET /api/settings": () => json({ update_check: false }),
      "PUT /api/settings": () => json({ update_check: true }),
    });
    render(<SetupHarness />);
    const checkbox = await screen.findByRole("checkbox", { name: "Check for new versions" });
    expect(checkbox).not.toBeChecked();
    await user.click(checkbox);
    expect(checkbox).toBeChecked();
    const put = calls.find((c) => c.method === "PUT" && c.url === "/api/settings");
    expect(put).toBeDefined();
    expect(JSON.parse(put?.body ?? "{}")).toEqual({ update_check: true });
  });

  it("checks now and shows the result line", async () => {
    const user = userEvent.setup();
    mockFetch({
      "GET /api/hardware": () => json(hardwareFixture),
      "GET /api/setup/checks": () => json(setupChecksFixture),
      "GET /api/setup/plan": () => json(setupPlanFixture),
      "GET /api/engines": () => json(enginesFixture),
      "GET /api/settings": () => json({ update_check: true }),
      "GET /api/update?force=1": () =>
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
    render(<SetupHarness initialOn />);
    await user.click(await screen.findByRole("button", { name: "Check now" }));
    expect(
      await screen.findByText("CivicAvatar v9.9.9 is out. You have 1.0.0."),
    ).toBeInTheDocument();
  });
});
