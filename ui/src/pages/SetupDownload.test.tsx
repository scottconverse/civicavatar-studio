import { describe, expect, it } from "vitest";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import SetupPage from "./Setup";
import type { SetupItemsResponse } from "../api";
import {
  enginesFixture,
  hardwareFixture,
  setupChecksFixture,
  setupPlanFixture,
} from "../test/fixtures";
import { json, mockFetch } from "../test/mockApi";

function renderPage() {
  return render(
    <SetupPage
      updateCheckOn={false}
      update={null}
      onUpdateCheckChange={() => {}}
      onUpdate={() => {}}
    />,
  );
}

function routes(extra: Record<string, () => Response> = {}) {
  return {
    "GET /api/hardware": () => json(hardwareFixture),
    "GET /api/engines": () => json(enginesFixture),
    "GET /api/settings": () => json({ update_check: false }),
    "GET /api/setup/checks": () => json(setupChecksFixture),
    "GET /api/setup/plan": () => json(setupPlanFixture),
    ...extra,
  };
}

describe("Setup downloads", () => {
  it("shows the pre-checks and the item list", async () => {
    mockFetch(routes());
    renderPage();

    expect(await screen.findByText("Windows 11 (build 22631).")).toBeInTheDocument();
    expect(screen.getByText(/Ollama is not installed/)).toBeInTheDocument();
    const list = screen.getByRole("list", { name: "Download items" });
    expect(within(list).getByText("ffmpeg-windows")).toBeInTheDocument();
    expect(within(list).getByText("yunet-face-detection")).toBeInTheDocument();
    expect(within(list).getByText("Ready")).toBeInTheDocument();
    expect(within(list).getByText("Not downloaded")).toBeInTheDocument();
  });

  it("starts a download and shows progress", async () => {
    const user = userEvent.setup();
    const downloading: SetupItemsResponse = {
      running: true,
      total_bytes: 264_268_459,
      done_bytes: 132_000_000,
      items: [
        {
          ...setupPlanFixture.items[1],
          state: "downloading",
          bytes_done: 132_000_000,
          bytes_total: 264_000_000,
          speed_bps: 20_000_000,
        },
      ],
    };
    mockFetch(
      routes({
        "POST /api/setup/start": () => json({ started: ["ffmpeg-windows"] }),
        "GET /api/setup/status": () => json(downloading),
      }),
    );
    renderPage();

    await user.click(await screen.findByRole("button", { name: "Start download" }));
    const list = screen.getByRole("list", { name: "Download items" });
    expect(await within(list).findByText("Downloading")).toBeInTheDocument();
    expect(within(list).getByText("132 MB of 264 MB")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Cancel" })).toBeEnabled();
  });

  it("installs the default OmniVoice and Gufo items and refreshes readiness", async () => {
    const user = userEvent.setup();
    const ids = [
      "omnivoice-extractor",
      "omnivoice-runtime",
      "omnivoice-base-q8",
      "omnivoice-tokenizer-q8",
      "gufo-windows",
    ];
    const items = ids.map((id) => ({ ...setupPlanFixture.items[1], id }));
    const total = items.reduce((bytes, item) => bytes + item.bytes_total, 0);
    let installed = false;
    let statusReads = 0;
    const { calls } = mockFetch(
      routes({
        "GET /api/setup/plan": () =>
          json({ running: false, items, total_bytes: total, done_bytes: 0 }),
        "GET /api/engines": () =>
          json({
            ...enginesFixture,
            engines: enginesFixture.engines.map((engine) =>
              engine.id === "voice.omnivoice" && !installed
                ? { ...engine, status: "not_ready" }
                : engine,
            ),
          }),
        "POST /api/setup/start": () => json({ started: ids }),
        "GET /api/setup/status": () => {
          installed = ++statusReads > 1;
          return json({
            running: !installed,
            items: items.map((item) => ({
              ...item,
              state: installed ? "present-ok" : "downloading",
            })),
            total_bytes: total,
            done_bytes: installed ? total : 0,
          });
        },
      }),
    );
    renderPage();

    const omni = await screen.findByRole("row", { name: /OmniVoice/ });
    expect(within(omni).getByText("Not ready")).toBeInTheDocument();
    const list = screen.getByRole("list", { name: "Download items" });
    for (const id of ids) {
      expect(within(list).getByText(id)).toBeInTheDocument();
    }
    await user.click(screen.getByRole("button", { name: "Start download" }));
    expect(calls).toContainEqual({ url: "/api/setup/start", method: "POST", body: "{}" });
    expect(await within(omni).findByText("Ready", {}, { timeout: 3000 })).toBeInTheDocument();
    expect(within(list).getAllByText("Ready")).toHaveLength(ids.length);
  });

  it("shows a plain sentence when the download cannot start", async () => {
    const user = userEvent.setup();
    mockFetch(
      routes({
        "POST /api/setup/start": () =>
          json({ error: "No items match this PC and the ids you gave." }, 500),
      }),
    );
    renderPage();

    await user.click(await screen.findByRole("button", { name: "Start download" }));
    expect(
      await screen.findByText("No items match this PC and the ids you gave."),
    ).toBeInTheDocument();
  });
});
