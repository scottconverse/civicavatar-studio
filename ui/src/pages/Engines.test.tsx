import { beforeEach, describe, expect, it } from "vitest";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import EnginesPage from "./Engines";
import { enginesFixture } from "../test/fixtures";
import { json, mockFetch } from "../test/mockApi";

const CLOUD_HEADING = "Cloud (uses your own subscription; picked by hand only)";

function writerCard(): HTMLElement {
  return screen.getByRole("article", { name: "Writer engines" });
}

function engineRow(label: string): HTMLElement {
  const row = screen.getByText(label).closest("li");
  if (row === null) {
    throw new Error(`No row found for ${label}`);
  }
  return row;
}

describe("Engines page", () => {
  beforeEach(() => {
    mockFetch({
      "GET /api/engines": () => json(enginesFixture),
      "PUT /api/engines/choice": () =>
        json({ choices: { ...enginesFixture.choices, writer: "writer.ollama-cloud" } }),
      "POST /api/engines/writer.ollama-local/test": () =>
        json({
          ok: true,
          engine: "writer.ollama-local",
          seconds: 1.2,
          summary: "Wrote a short sentence about the town hall.",
          output_url: "/api/engine-tests/writer.txt",
        }),
      "POST /api/engines/voice.omnivoice/test": () =>
        json({
          ok: true,
          engine: "voice.omnivoice",
          seconds: 1.2,
          summary: "Made 2.9 s of speech.",
          output_url: "/api/engine-tests/voice.omnivoice.wav",
        }),
      "POST /api/engines/voice.gufo/test": () =>
        json({ ok: false, error: "The voice model is not loaded." }),
      "POST /api/engines/ears.gufo/test": () =>
        json({ error: "Not built yet" }, 501),
    });
  });

  it("lists the engines in each picker with local ones first", async () => {
    render(<EnginesPage />);
    await screen.findByRole("article", { name: "Writer engines" });
    const select = within(writerCard()).getByRole("combobox", { name: "Engine" });
    expect(
      within(select).getByRole("option", { name: "Automatic (engines on this PC only)" }),
    ).toBeInTheDocument();
    expect(within(select).getByRole("option", { name: /Ollama on this PC/ })).toBeInTheDocument();
    expect(within(select).getByRole("option", { name: /Ollama Cloud/ })).toBeInTheDocument();

    const groups = within(select).getAllByRole("group");
    expect(groups).toHaveLength(2);
    expect(groups[0]).toHaveAccessibleName("On this PC");
    expect(groups[1]).toHaveAccessibleName(CLOUD_HEADING);
    expect(within(groups[0]).getByRole("option", { name: /Ollama on this PC/ })).toBeInTheDocument();
    expect(within(groups[1]).getByRole("option", { name: /Claude Code/ })).toBeInTheDocument();
  });

  it("puts a Cloud heading after the engines on this PC", async () => {
    render(<EnginesPage />);
    await screen.findByRole("article", { name: "Writer engines" });
    expect(within(writerCard()).getByRole("heading", { name: CLOUD_HEADING })).toBeInTheDocument();
  });

  it("saves the choice with PUT when the picker changes", async () => {
    const user = userEvent.setup();
    const { calls } = mockFetch({
      "GET /api/engines": () => json(enginesFixture),
      "PUT /api/engines/choice": () =>
        json({ choices: { ...enginesFixture.choices, writer: "writer.ollama-cloud" } }),
    });
    render(<EnginesPage />);
    await screen.findByRole("article", { name: "Writer engines" });
    const select = within(writerCard()).getByRole("combobox", { name: "Engine" });
    await user.selectOptions(select, "writer.ollama-cloud");

    const put = calls.find((c) => c.method === "PUT" && c.url === "/api/engines/choice");
    expect(put).toBeDefined();
    expect(JSON.parse(put?.body ?? "{}")).toEqual({ job: "writer", engine: "writer.ollama-cloud" });
    expect(select).toHaveValue("writer.ollama-cloud");
  });

  it("shows not-built engines as disabled", async () => {
    render(<EnginesPage />);
    await screen.findByRole("article", { name: "Ears engines" });
    const select = within(screen.getByRole("article", { name: "Ears engines" })).getByRole(
      "combobox",
      { name: "Engine" },
    );
    const whisper = within(select).getByRole("option", { name: /whisper.cpp/ });
    expect(whisper).toBeDisabled();
  });

  it("shows a worked test with time and summary", async () => {
    const user = userEvent.setup();
    render(<EnginesPage />);
    await screen.findByRole("article", { name: "Writer engines" });
    const row = engineRow("Ollama on this PC");
    await user.click(within(row).getByRole("button", { name: "Test" }));
    expect(await within(row).findByText("Worked in 1.2 s")).toBeInTheDocument();
    expect(within(row).getByText("Wrote a short sentence about the town hall.")).toBeInTheDocument();
    expect(within(row).getByRole("link", { name: "Open the test text" })).toHaveAttribute(
      "href",
      "/api/engine-tests/writer.txt",
    );
  });

  it("places OmniVoice before Gufo and plays the test from the chosen engine", async () => {
    const user = userEvent.setup();
    render(<EnginesPage />);
    const voice = await screen.findByRole("article", { name: "Voice engines" });
    const picker = within(voice).getByRole("combobox", { name: "Engine" });
    expect(picker).toHaveValue("auto");
    const options = within(picker).getAllByRole("option") as HTMLOptionElement[];
    expect(options.map((option) => option.value)).toEqual(["auto", "voice.omnivoice", "voice.gufo"]);

    const row = engineRow("OmniVoice");
    await user.click(within(row).getByRole("button", { name: "Test" }));
    expect(await within(row).findByRole("link", { name: "Open the sound file" })).toHaveAttribute(
      "href",
      "/api/engine-tests/voice.omnivoice.wav",
    );
  });

  it("shows a failed test in plain words", async () => {
    const user = userEvent.setup();
    render(<EnginesPage />);
    await screen.findByRole("article", { name: "Voice engines" });
    const row = engineRow("Gufo voice");
    await user.click(within(row).getByRole("button", { name: "Test" }));
    expect(
      await within(row).findByText("The test failed: The voice model is not loaded."),
    ).toBeInTheDocument();
  });

  it("shows the not-built text for a 501 answer", async () => {
    const user = userEvent.setup();
    render(<EnginesPage />);
    await screen.findByRole("article", { name: "Ears engines" });
    const row = engineRow("Gufo ears");
    await user.click(within(row).getByRole("button", { name: "Test" }));
    expect(await within(row).findByText("This test is not built yet.")).toBeInTheDocument();
  });

  it("disables Test when the engine is not ready", async () => {
    render(<EnginesPage />);
    await screen.findByRole("article", { name: "Writer engines" });
    const row = engineRow("Antigravity CLI");
    expect(within(row).getByRole("button", { name: "Test" })).toBeDisabled();
  });
});
