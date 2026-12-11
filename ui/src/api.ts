// Typed client for the Phase 3 API contract (docs/PHASE3-PLAN.md).
// All calls are same-origin: the Rust server serves this app under /app/ and the API under /api/.

export type Job = "writer" | "voice" | "face" | "ears";
export type EngineWhere = "local" | "cloud";
export type EngineStatus = "ready" | "not_ready" | "not_built";

export interface Engine {
  id: string;
  job: Job;
  label: string;
  where: EngineWhere;
  built: boolean;
  status: EngineStatus;
  status_detail: string;
}

export interface EnginesResponse {
  jobs: Job[];
  engines: Engine[];
  choices: Record<string, string>;
  auto_order: Record<string, string[]>;
}

export interface ChoiceResponse {
  choices: Record<string, string>;
}

export interface EngineTestOk {
  ok: true;
  engine: string;
  seconds: number;
  summary: string;
  output_url: string | null;
}

export interface EngineTestFail {
  ok: false;
  error: string;
}

export type EngineTestResult = EngineTestOk | EngineTestFail;

export interface Signin {
  engine: string;
  label: string;
  installed: boolean;
  signed_in: boolean | null;
  detail: string;
  signin_command: string;
}

export interface SigninsResponse {
  signins: Signin[];
}

// Phase 4 (docs/PHASE4-PLAN.md): presenters, twin footage, script writing, jobs.

export interface ProfileInfo {
  id: string;
  name: string;
  has_portrait: boolean;
  has_voice: boolean;
  transcript: string;
  portrait_url: string | null;
  voice_url: string | null;
  has_twin_footage?: boolean;
}

export type VideoMode = "photo" | "twin";

export type JobStatus =
  | "QUEUED"
  | "RUNNING"
  | "SUCCEEDED"
  | "FAILED"
  | "CANCELLED"
  | "INTERRUPTED";

export interface JobInfo {
  id: string;
  title: string;
  profile_id: string;
  script_text: string;
  language: string;
  status: JobStatus | string;
  stage: string;
  progress_pct: number;
  output_mp4: string | null;
  error_msg: string | null;
  created_at: number;
}

export interface ScriptResult {
  text: string;
  engine: string;
  seconds_taken: number;
}

export type ScriptSource = "topic" | "url" | "text";

export function getProfiles(): Promise<ProfileInfo[]> {
  return request<ProfileInfo[]>("/api/profiles");
}

export interface CreatePresenterResult {
  profileId: string;
  /** Set when the presenter was created but the optional voice sample failed. */
  voiceError: string | null;
}

/**
 * Create a presenter from a name, a photo and an optional voice sample.
 * Uses the existing import route, then the voice-sample route when a sample
 * was picked.
 */
export async function createPresenter(
  name: string,
  photo: File,
  voice?: File,
): Promise<CreatePresenterResult> {
  const form = new FormData();
  form.append("display_name", name);
  form.append("portrait", photo, photo.name);
  const res = await fetch("/api/profiles/import", { method: "POST", body: form });
  if (!res.ok) {
    throw new ApiError(await errorMessage(res), res.status);
  }
  const body = (await res.json()) as { profile_id?: string };
  const profileId = body.profile_id;
  if (profileId === undefined || profileId === "") {
    throw new Error("The presenter could not be created.");
  }

  let voiceError: string | null = null;
  if (voice !== undefined) {
    const voiceForm = new FormData();
    voiceForm.append("file", voice, voice.name);
    const voiceRes = await fetch(
      `/api/profiles/${encodeURIComponent(profileId)}/voice-sample`,
      { method: "POST", body: voiceForm },
    );
    if (!voiceRes.ok) {
      voiceError = await errorMessage(voiceRes);
    }
  }
  return { profileId, voiceError };
}

async function errorMessage(res: Response): Promise<string> {
  let message = res.statusText || `HTTP ${res.status}`;
  try {
    const body: unknown = await res.json();
    if (
      body !== null &&
      typeof body === "object" &&
      "error" in body &&
      typeof (body as { error: unknown }).error === "string"
    ) {
      message = (body as { error: string }).error;
    }
  } catch {
    // Keep the status text when the body is not JSON.
  }
  return message;
}

/** Upload the presenter's twin footage (multipart `file`). */
export async function uploadFootage(profileId: string, file: File): Promise<void> {
  const form = new FormData();
  form.append("file", file);
  const res = await fetch(`/api/profiles/${encodeURIComponent(profileId)}/footage`, {
    method: "POST",
    body: form,
  });
  if (!res.ok) {
    let message = res.statusText || `HTTP ${res.status}`;
    try {
      const body: unknown = await res.json();
      if (
        body !== null &&
        typeof body === "object" &&
        "error" in body &&
        typeof (body as { error: unknown }).error === "string"
      ) {
        message = (body as { error: string }).error;
      }
    } catch {
      // Keep the status text when the body is not JSON.
    }
    throw new ApiError(message, res.status);
  }
}

export function draftScript(
  source: ScriptSource,
  value: string,
  seconds: number,
): Promise<ScriptResult> {
  return request<ScriptResult>("/api/script/draft", {
    method: "POST",
    body: JSON.stringify({ source, value, seconds }),
  });
}

export function translateScript(text: string, language: string): Promise<ScriptResult> {
  return request<ScriptResult>("/api/script/translate", {
    method: "POST",
    body: JSON.stringify({ text, language }),
  });
}

export interface NewJob {
  profileId: string;
  text: string;
  mode: VideoMode;
  language: string;
  captions: boolean;
  /** Photo jobs only: "real_room" (default) or "custom:<file>". */
  bgMode?: string;
}

export function submitJob(job: NewJob): Promise<JobInfo> {
  // The server reads `text` as an alias of `script_text`. Send only one:
  // sending both is a duplicate field and the server answers 422.
  return request<JobInfo>("/api/jobs", {
    method: "POST",
    body: JSON.stringify({
      profile_id: job.profileId,
      text: job.text,
      mode: job.mode,
      language: job.language,
      captions: job.captions,
      ...(job.bgMode !== undefined ? { bg_mode: job.bgMode } : {}),
    }),
  });
}

export interface BackgroundsResponse {
  custom: string[];
  /** False when the separate RVM cutout add-on is not installed. */
  cutout_available: boolean;
}

/** Background files in the backgrounds folder (the built-ins are among them). */
export function getBackgrounds(): Promise<BackgroundsResponse> {
  return request<BackgroundsResponse>("/api/backgrounds");
}

export interface UploadedBackground {
  filename: string;
  bg_mode: string;
}

/** Upload a background image or MP4 (multipart field `file`). */
export async function uploadBackground(file: File): Promise<UploadedBackground> {
  const form = new FormData();
  form.append("file", file);
  const res = await fetch("/api/backgrounds/upload", { method: "POST", body: form });
  if (!res.ok) {
    let message = res.statusText || `HTTP ${res.status}`;
    try {
      const body: unknown = await res.json();
      if (
        body !== null &&
        typeof body === "object" &&
        "error" in body &&
        typeof (body as { error: unknown }).error === "string"
      ) {
        message = (body as { error: string }).error;
      }
    } catch {
      // Keep the status text when the body is not JSON.
    }
    throw new ApiError(message, res.status);
  }
  return (await res.json()) as UploadedBackground;
}

/** URL of a background file, served by the API. */
export function backgroundUrl(filename: string): string {
  return `/api/backgrounds/${encodeURIComponent(filename)}`;
}

export function getJobs(): Promise<JobInfo[]> {
  return request<JobInfo[]>("/api/jobs");
}

export interface Gpu {
  name: string;
  vendor: "amd" | "nvidia" | "apple" | "other";
  vram_gb: number | null;
}

export interface Hardware {
  os: string;
  cpu: string;
  ram_gb: number;
  gpus: Gpu[];
  services: {
    gufo: boolean;
    ollama: boolean;
    flashhead_python: boolean;
  };
}

// Phase 5: the opt-in update check.

export interface Settings {
  update_check: boolean;
}

export interface UpdateInfo {
  enabled: boolean;
  current: string;
  latest?: string;
  newer: boolean;
  url?: string;
  checked_at?: string;
  error: string | null;
}

export function getSettings(): Promise<Settings> {
  return request<Settings>("/api/settings");
}

export function putSettings(updateCheck: boolean): Promise<Settings> {
  return request<Settings>("/api/settings", {
    method: "PUT",
    body: JSON.stringify({ update_check: updateCheck }),
  });
}

/** The newest release. `force` re-checks now instead of using the daily cache. */
export function getUpdate(force = false): Promise<UpdateInfo> {
  return request<UpdateInfo>(force ? "/api/update?force=1" : "/api/update");
}

/** An HTTP error from the API. `status` is the HTTP status code. */
export class ApiError extends Error {
  readonly status: number;

  constructor(message: string, status: number) {
    super(message);
    this.name = "ApiError";
    this.status = status;
  }
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    ...init,
    headers: {
      "Content-Type": "application/json",
      ...(init?.headers ?? {}),
    },
  });
  if (!res.ok) {
    let message = res.statusText || `HTTP ${res.status}`;
    try {
      const body: unknown = await res.json();
      if (
        body !== null &&
        typeof body === "object" &&
        "error" in body &&
        typeof (body as { error: unknown }).error === "string"
      ) {
        message = (body as { error: string }).error;
      }
    } catch {
      // Keep the status text when the body is not JSON.
    }
    throw new ApiError(message, res.status);
  }
  if (res.status === 204) {
    return undefined as T;
  }
  return (await res.json()) as T;
}

export function getEngines(): Promise<EnginesResponse> {
  return request<EnginesResponse>("/api/engines");
}

export function putEngineChoice(job: Job, engine: string): Promise<ChoiceResponse> {
  return request<ChoiceResponse>("/api/engines/choice", {
    method: "PUT",
    body: JSON.stringify({ job, engine }),
  });
}

export function testEngine(id: string): Promise<EngineTestResult> {
  return request<EngineTestResult>(`/api/engines/${encodeURIComponent(id)}/test`, {
    method: "POST",
  });
}

export function getSignins(): Promise<SigninsResponse> {
  return request<SigninsResponse>("/api/signins");
}

export function getHardware(): Promise<Hardware> {
  return request<Hardware>("/api/hardware");
}

export interface Health {
  status: string;
  version: string;
}

export function getHealth(): Promise<Health> {
  return request<Health>("/api/health");
}

// Phase 6: setup pre-checks and the downloader.

export type CheckLevel = "ok" | "warn" | "fail";

export interface SetupCheck {
  id: string;
  label: string;
  level: CheckLevel;
  detail: string;
}

export type SetupItemState =
  | "missing"
  | "present-ok"
  | "present-bad-hash"
  | "downloading"
  | "done"
  | "failed"
  | "cancelled"
  | "skipped"
  | "external";

export interface SetupItem {
  id: string;
  kind: string;
  group: string;
  licence: string;
  hardware: string;
  required: boolean;
  state: SetupItemState;
  bytes_done: number;
  bytes_total: number;
  speed_bps: number;
  message?: string;
}

export interface SetupItemsResponse {
  running: boolean;
  items: SetupItem[];
  total_bytes: number;
  done_bytes: number;
  log?: string[];
}

export function getSetupChecks(): Promise<SetupCheck[]> {
  return request<SetupCheck[]>("/api/setup/checks");
}

export function getSetupPlan(): Promise<SetupItemsResponse> {
  return request<SetupItemsResponse>("/api/setup/plan");
}

export function getSetupStatus(): Promise<SetupItemsResponse> {
  return request<SetupItemsResponse>("/api/setup/status");
}

export function startSetup(only?: string[]): Promise<{ started: string[] }> {
  return request<{ started: string[] }>("/api/setup/start", {
    method: "POST",
    body: JSON.stringify(only === undefined ? {} : { only }),
  });
}

export function cancelSetup(): Promise<{ cancelling: boolean }> {
  return request<{ cancelling: boolean }>("/api/setup/cancel", { method: "POST" });
}
