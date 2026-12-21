import { beforeEach, describe, expect, it } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import MakeVideoPage from "./MakeVideo";
import type { JobInfo, ProfileInfo, ScriptResult } from "../api";
import { json, mockFetch } from "../test/mockApi";

const profiles: ProfileInfo[] = [
  {
    id: "test-presenter-current",
    name: "Test Presenter",
    has_portrait: true,
    has_voice: true,
    transcript: "",
    portrait_url: null,
    voice_url: null,
    has_twin_footage: false,
  },
];

function jobFor(language: string, status = "QUEUED"): JobInfo {
  return {
    id: `job-${language.toLowerCase()}`,
    title: "Clip",
    profile_id: "test-presenter-current",
    script_text: "Hello.",
    language,
    status,
    stage: status === "SUCCEEDED" ? "Verified MP4 ready" : "Waiting for GPU queue",
    progress_pct: status === "SUCCEEDED" ? 100 : 0,
    output_mp4: status === "SUCCEEDED" ? "C:/out/clip.mp4" : null,
    error_msg: null,
    created_at: 0,
  };
}

function scriptResult(text: string): ScriptResult {
  return { text, engine: "Ollama on this PC", seconds_taken: 1.5 };
}

const builtinBackgrounds = [
  "Studio_Civic_Hall.jpg",
  "Studio_Modern_Newsroom.jpg",
  "Studio_Tech_Acoustic.jpg",
  "Studio_Warm_Bookshelf.jpg",
];

describe("Make a video page", () => {
  beforeEach(() => {
    mockFetch({
      "GET /api/profiles": () => json(profiles),
      "GET /api/backgrounds": () => json({ custom: builtinBackgrounds, cutout_available: true }),
    });
  });

  it("shows the create card when there are no presenters", async () => {
    mockFetch({
      "GET /api/profiles": () => json([]),
      "GET /api/backgrounds": () => json({ custom: builtinBackgrounds, cutout_available: true }),
    });
    render(<MakeVideoPage />);
    expect(
      await screen.findByRole("heading", { name: "Create your presenter" }),
    ).toBeInTheDocument();
    expect(screen.getByLabelText("Name")).toBeInTheDocument();
    expect(screen.getByLabelText("Photo of the presenter (required)")).toBeInTheDocument();
    expect(screen.getByLabelText("Voice sample (optional)")).toBeInTheDocument();
    expect(screen.queryByRole("combobox", { name: "Who is speaking" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Create presenter" })).toBeDisabled();
  });

  it("creates a presenter and then shows the normal form", async () => {
    const user = userEvent.setup();
    let profileCalls = 0;
    const created: ProfileInfo[] = [{ ...profiles[0], id: "new-presenter", name: "New Presenter" }];
    const { calls } = mockFetch({
      "GET /api/profiles": () => {
        profileCalls += 1;
        return json(profileCalls === 1 ? [] : created);
      },
      "GET /api/backgrounds": () => json({ custom: builtinBackgrounds, cutout_available: true }),
      "POST /api/profiles/import": () => json({ profile_id: "new-presenter" }),
      "POST /api/profiles/new-presenter/voice-sample": () => json({ job_id: "voice-1" }),
    });
    render(<MakeVideoPage />);
    await screen.findByRole("heading", { name: "Create your presenter" });

    await user.type(screen.getByLabelText("Name"), "New Presenter");
    await user.upload(
      screen.getByLabelText("Photo of the presenter (required)"),
      new File(["pixels"], "face.png", { type: "image/png" }),
    );
    await user.upload(
      screen.getByLabelText("Voice sample (optional)"),
      new File(["sound"], "voice.wav", { type: "audio/wav" }),
    );
    await user.click(screen.getByRole("button", { name: "Create presenter" }));

    await waitFor(() =>
      expect(calls.some((c) => c.url === "/api/profiles/import")).toBe(true),
    );
    await waitFor(() => expect(profileCalls).toBeGreaterThan(1));
    expect(
      await screen.findByRole("combobox", { name: "Who is speaking" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Create your presenter" })).not.toBeInTheDocument();

    const imports = calls.filter((c) => c.url === "/api/profiles/import");
    expect(imports).toHaveLength(1);
    expect(imports[0].method).toBe("POST");
    expect(calls.some((c) => c.url === "/api/profiles/new-presenter/voice-sample")).toBe(true);
  });

  it("shows the presenter, video format, script, languages and captions", async () => {
    render(<MakeVideoPage />);
    expect(await screen.findByRole("heading", { name: "Make a video" })).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "Who is speaking" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Video format" })).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: "Photo avatar" })).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "What to say" })).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "English" })).toBeChecked();
    expect(screen.getByRole("checkbox", { name: "Burn captions into the video" })).toBeChecked();
  });

  it("offers upload or existing footage after choosing Video Twin", async () => {
    const user = userEvent.setup();
    mockFetch({
      "GET /api/profiles": () => json([
        profiles[0],
        { ...profiles[0], id: "ready-presenter", name: "Ready Presenter", has_twin_footage: true },
      ]),
      "GET /api/backgrounds": () => json({ custom: [], cutout_available: false }),
    });
    render(<MakeVideoPage />);
    const twin = await screen.findByRole("radio", { name: "Video Twin" });
    expect(screen.queryByLabelText("Footage of the presenter (MP4)")).not.toBeInTheDocument();
    await user.click(twin);
    expect(twin).toBeChecked();
    expect(screen.getByLabelText("Footage of the presenter (MP4)")).toBeVisible();
    await user.type(screen.getByRole("textbox", { name: "What to say" }), "Here is today's update.");
    expect(screen.getByRole("button", { name: "Make video" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: /Use Ready Presenter/ }));
    expect(screen.getByRole("combobox", { name: "Who is speaking" })).toHaveValue("ready-presenter");
    expect(screen.getByText(/footage is already attached/)).toBeVisible();
    expect(screen.getByLabelText("Footage of the presenter (MP4)")).not.toBeVisible();
    expect(screen.queryByRole("heading", { name: "Background" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Make video" })).toBeEnabled();
  });

  it("fills the script box when the draft comes back", async () => {
    const user = userEvent.setup();
    mockFetch({
      "GET /api/profiles": () => json(profiles),
      "GET /api/backgrounds": () => json({ custom: builtinBackgrounds, cutout_available: true }),
      "POST /api/script/draft": () => json(scriptResult("The town hall opens at nine.")),
    });
    render(<MakeVideoPage />);
    await screen.findByRole("textbox", { name: "What to say" });

    await user.type(screen.getByRole("textbox", { name: "Topic" }), "town hall hours");
    await user.click(screen.getByRole("button", { name: "Write it for me" }));

    await waitFor(() =>
      expect(screen.getByRole("textbox", { name: "What to say" })).toHaveValue(
        "The town hall opens at nine.",
      ),
    );
    expect(screen.getByText(/Written by Ollama on this PC in 1.5 s/)).toBeInTheDocument();
  });

  it("translates once and posts one job per language", async () => {
    const user = userEvent.setup();
    const { calls } = mockFetch({
      "GET /api/profiles": () => json(profiles),
      "GET /api/backgrounds": () => json({ custom: builtinBackgrounds, cutout_available: true }),
      "POST /api/script/translate": () => json(scriptResult("Hola a todos.")),
      "POST /api/jobs": (init) => json(jobFor(JSON.parse(String(init?.body)).language)),
      "GET /api/jobs": () =>
        json([jobFor("English"), jobFor("Spanish")]),
    });
    render(<MakeVideoPage />);
    await screen.findByRole("textbox", { name: "What to say" });

    await user.type(screen.getByRole("textbox", { name: "What to say" }), "Hello everyone.");
    await user.click(screen.getByRole("checkbox", { name: "Spanish" }));
    await waitFor(() =>
      expect(screen.getByRole("textbox", { name: "Spanish script" })).toHaveValue("Hola a todos."),
    );

    await user.click(screen.getByRole("button", { name: "Make video" }));
    await screen.findByLabelText("English job");

    const translates = calls.filter((c) => c.url === "/api/script/translate");
    expect(translates).toHaveLength(1);
    expect(JSON.parse(String(translates[0].body))).toMatchObject({
      text: "Hello everyone.",
      language: "Spanish",
    });

    const posts = calls.filter((c) => c.method === "POST" && c.url === "/api/jobs");
    expect(posts).toHaveLength(2);
    const bodies = posts.map((c) => JSON.parse(String(c.body)));
    expect(bodies.map((b) => b.language)).toEqual(["English", "Spanish"]);
    expect(bodies.map((b) => b.text)).toEqual(["Hello everyone.", "Hola a todos."]);
  });

  it("sends the captions toggle", async () => {
    const user = userEvent.setup();
    const { calls } = mockFetch({
      "GET /api/profiles": () => json(profiles),
      "GET /api/backgrounds": () => json({ custom: builtinBackgrounds, cutout_available: true }),
      "POST /api/jobs": () => json(jobFor("English")),
      "GET /api/jobs": () => json([jobFor("English")]),
    });
    render(<MakeVideoPage />);
    await screen.findByRole("textbox", { name: "What to say" });
    await user.type(screen.getByRole("textbox", { name: "What to say" }), "Hello everyone.");
    await user.click(screen.getByRole("checkbox", { name: "Burn captions into the video" }));
    await user.click(screen.getByRole("button", { name: "Make video" }));

    await screen.findByLabelText("English job");
    const post = calls.find((c) => c.method === "POST" && c.url === "/api/jobs");
    expect(JSON.parse(String(post?.body)).captions).toBe(false);
  });

  it("posts the script once as text, never as script_text", async () => {
    const user = userEvent.setup();
    const { calls } = mockFetch({
      "GET /api/profiles": () => json(profiles),
      "GET /api/backgrounds": () => json({ custom: builtinBackgrounds, cutout_available: true }),
      "POST /api/jobs": () => json(jobFor("English")),
      "GET /api/jobs": () => json([jobFor("English")]),
    });
    render(<MakeVideoPage />);
    await screen.findByRole("textbox", { name: "What to say" });
    await user.type(screen.getByRole("textbox", { name: "What to say" }), "Hello everyone.");
    await user.click(screen.getByRole("button", { name: "Make video" }));

    await screen.findByLabelText("English job");
    const post = calls.find((c) => c.method === "POST" && c.url === "/api/jobs");
    const body = JSON.parse(String(post?.body));
    expect(body.text).toBe("Hello everyone.");
    expect(body).not.toHaveProperty("script_text");
  });

  it("shows the player and caption links when the job succeeds", async () => {
    const user = userEvent.setup();
    mockFetch({
      "GET /api/profiles": () => json(profiles),
      "GET /api/backgrounds": () => json({ custom: builtinBackgrounds, cutout_available: true }),
      "POST /api/jobs": () => json(jobFor("English")),
      "GET /api/jobs": () => json([jobFor("English", "SUCCEEDED")]),
    });
    render(<MakeVideoPage />);
    await screen.findByRole("textbox", { name: "What to say" });
    await user.type(screen.getByRole("textbox", { name: "What to say" }), "Hello everyone.");
    await user.click(screen.getByRole("button", { name: "Make video" }));

    const video = await screen.findByLabelText("English video");
    expect(within(video.closest("li") as HTMLElement).getByText("Captions (.srt)")).toHaveAttribute(
      "href",
      "/api/jobs/job-english/captions.srt",
    );
  });

  it("shows the background picker for the photo avatar only", async () => {
    const user = userEvent.setup();
    const twinProfiles: ProfileInfo[] = [{ ...profiles[0], has_twin_footage: true }];
    mockFetch({
      "GET /api/profiles": () => json(twinProfiles),
      "GET /api/backgrounds": () => json({ custom: builtinBackgrounds, cutout_available: true }),
    });
    render(<MakeVideoPage />);

    expect(await screen.findByRole("heading", { name: "Background" })).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: "My own room (no change)" })).toBeChecked();

    await user.click(screen.getByRole("radio", { name: "Video Twin" }));
    expect(screen.queryByRole("heading", { name: "Background" })).not.toBeInTheDocument();

    await user.click(screen.getByRole("radio", { name: "Photo avatar" }));
    expect(screen.getByRole("heading", { name: "Background" })).toBeInTheDocument();
  });

  it("lists the four built-in backgrounds with plain names", async () => {
    render(<MakeVideoPage />);
    await screen.findByRole("heading", { name: "Background" });
    for (const name of ["Civic Hall", "Modern Newsroom", "Tech Acoustic", "Warm Bookshelf"]) {
      expect(screen.getByRole("radio", { name })).toBeInTheDocument();
    }
    expect(screen.getByLabelText("Upload a background")).toBeInTheDocument();
    expect(screen.getByText("Photo, slide (as an image) or MP4 video.")).toBeInTheDocument();
  });

  it("keeps only My own room when the cutout add-on is not installed", async () => {
    mockFetch({
      "GET /api/profiles": () => json(profiles),
      "GET /api/backgrounds": () =>
        json({ custom: builtinBackgrounds, cutout_available: false }),
    });
    render(<MakeVideoPage />);
    await screen.findByRole("heading", { name: "Background" });

    expect(
      screen.getByText("Background cutout is not installed. Install it on the Setup page."),
    ).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: "My own room (no change)" })).toBeChecked();
    expect(screen.queryByRole("radio", { name: "Civic Hall" })).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Upload a background")).not.toBeInTheDocument();
  });

  it("uploads a background and selects the uploaded one", async () => {
    const user = userEvent.setup();
    let files = [...builtinBackgrounds];
    const sent: { file: File | null } = { file: null };
    mockFetch({
      "GET /api/profiles": () => json(profiles),
      "GET /api/backgrounds": () => json({ custom: files, cutout_available: true }),
      "POST /api/backgrounds/upload": (init) => {
        const form = init?.body as FormData;
        sent.file = form.get("file") as File;
        files = [...files, "sunset.jpg"];
        return json({ filename: "sunset.jpg", bg_mode: "custom:sunset.jpg" });
      },
    });
    render(<MakeVideoPage />);
    await screen.findByRole("heading", { name: "Background" });

    const file = new File(["pixels"], "sunset.jpg", { type: "image/jpeg" });
    await user.upload(screen.getByLabelText("Upload a background"), file);

    const uploaded = await screen.findByRole("radio", { name: "sunset" });
    expect(uploaded).toBeChecked();
    expect(sent.file?.name).toBe("sunset.jpg");
  });

  it("sends bg_mode for photo jobs and not for twin jobs", async () => {
    const user = userEvent.setup();
    const twinProfiles: ProfileInfo[] = [{ ...profiles[0], has_twin_footage: true }];
    const { calls } = mockFetch({
      "GET /api/profiles": () => json(twinProfiles),
      "GET /api/backgrounds": () => json({ custom: builtinBackgrounds, cutout_available: true }),
      "POST /api/jobs": () => json(jobFor("English")),
      "GET /api/jobs": () => json([jobFor("English")]),
    });
    render(<MakeVideoPage />);
    await screen.findByRole("textbox", { name: "What to say" });
    await user.type(screen.getByRole("textbox", { name: "What to say" }), "Hello everyone.");

    await user.click(screen.getByRole("radio", { name: "Civic Hall" }));
    await user.click(screen.getByRole("button", { name: "Make video" }));
    await screen.findByLabelText("English job");
    const photoPost = calls.find((c) => c.method === "POST" && c.url === "/api/jobs");
    expect(JSON.parse(String(photoPost?.body)).bg_mode).toBe("custom:Studio_Civic_Hall.jpg");

    await user.click(screen.getByRole("radio", { name: "Video Twin" }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Make video" })).toBeEnabled(),
    );
    await user.click(screen.getByRole("button", { name: "Make video" }));
    await waitFor(() => {
      const posts = calls.filter((c) => c.method === "POST" && c.url === "/api/jobs");
      expect(posts).toHaveLength(2);
      expect(JSON.parse(String(posts[1].body))).not.toHaveProperty("bg_mode");
    });
  });
});
