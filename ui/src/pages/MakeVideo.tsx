import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type FormEvent,
} from "react";
import {
  backgroundUrl,
  createPresenter,
  draftScript,
  getBackgrounds,
  getJobs,
  getProfiles,
  submitJob,
  translateScript,
  uploadBackground,
  uploadFootage,
  type JobInfo,
  type ProfileInfo,
  type ScriptSource,
  type VideoMode,
} from "../api";

const LANGUAGES = [
  "English",
  "Spanish",
  "French",
  "German",
  "Portuguese",
  "Italian",
  "Chinese",
  "Japanese",
  "Korean",
] as const;

const WORDS_PER_MINUTE = 150;
const POLL_MS = 3000;

const REAL_ROOM = "real_room";

/** The four backgrounds that ship with the app, in display order. */
const BUILTIN_BACKGROUNDS = [
  { file: "Studio_Civic_Hall.jpg", label: "Civic Hall" },
  { file: "Studio_Modern_Newsroom.jpg", label: "Modern Newsroom" },
  { file: "Studio_Tech_Acoustic.jpg", label: "Tech Acoustic" },
  { file: "Studio_Warm_Bookshelf.jpg", label: "Warm Bookshelf" },
] as const;

const BUILTIN_FILES: ReadonlySet<string> = new Set(BUILTIN_BACKGROUNDS.map((b) => b.file));

function plainFileName(file: string): string {
  return file
    .replace(/\.[^.]+$/, "")
    .replace(/[_-]+/g, " ")
    .trim();
}

function BackgroundThumb({ file }: { file: string }) {
  if (file.toLowerCase().endsWith(".mp4")) {
    return <span className="bg-thumb bg-thumb-video">MP4</span>;
  }
  return <img className="bg-thumb" src={backgroundUrl(file)} alt="" />;
}

const SOURCE_LABELS: Record<ScriptSource, string> = {
  topic: "Topic",
  url: "Web page link",
  text: "My notes",
};

const STATUS_LABELS: Record<string, string> = {
  QUEUED: "Waiting",
  RUNNING: "Working",
  SUCCEEDED: "Done",
  FAILED: "Failed",
  CANCELLED: "Cancelled",
  INTERRUPTED: "Interrupted",
};

function wordCount(text: string): number {
  const trimmed = text.trim();
  return trimmed === "" ? 0 : trimmed.split(/\s+/).length;
}

export function lengthText(text: string): string {
  const seconds = Math.round((wordCount(text) / WORDS_PER_MINUTE) * 60);
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  return `${minutes}:${String(rest).padStart(2, "0")}`;
}

function isActive(job: JobInfo): boolean {
  return job.status === "QUEUED" || job.status === "RUNNING";
}

function errorText(err: unknown, fallback: string): string {
  return err instanceof Error && err.message !== "" ? err.message : fallback;
}

function JobCard({ job, captions }: { job: JobInfo; captions: boolean }) {
  const done = job.status === "SUCCEEDED";
  return (
    <li className="job-card" aria-label={`${job.language} job`}>
      <div className="engine-head">
        <span className="engine-label">{job.language}</span>
        <span className="badge">{STATUS_LABELS[job.status] ?? job.status}</span>
      </div>
      <p className="hint">{job.stage}</p>
      {!done && job.status !== "FAILED" && (
        <>
          <progress value={job.progress_pct} max={100} aria-label="Progress" />
          <p className="hint">{Math.round(job.progress_pct)}%</p>
        </>
      )}
      {job.status === "FAILED" && (
        <p className="error">{job.error_msg ?? "The video could not be made."}</p>
      )}
      {done && (
        <div className="output">
          <video controls src={`/api/jobs/${job.id}/video`} aria-label={`${job.language} video`} />
          {captions && (
            <p className="hint">
              <a href={`/api/jobs/${job.id}/captions.srt`}>Captions (.srt)</a>
              {" · "}
              <a href={`/api/jobs/${job.id}/captions.vtt`}>Captions (.vtt)</a>
            </p>
          )}
        </div>
      )}
    </li>
  );
}

export default function MakeVideoPage() {
  const [profiles, setProfiles] = useState<ProfileInfo[]>([]);
  const [profileId, setProfileId] = useState("");
  const [loadError, setLoadError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);

  const [newName, setNewName] = useState("");
  const [newPhoto, setNewPhoto] = useState<File | null>(null);
  const [newVoice, setNewVoice] = useState<File | null>(null);
  const [creating, setCreating] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  const [createNotice, setCreateNotice] = useState<string | null>(null);

  const [mode, setMode] = useState<VideoMode>("photo");
  const [uploading, setUploading] = useState(false);
  const [footageError, setFootageError] = useState<string | null>(null);

  const [bgFiles, setBgFiles] = useState<string[]>([]);
  const [cutoutAvailable, setCutoutAvailable] = useState(true);
  const [bgMode, setBgMode] = useState<string>(REAL_ROOM);
  const [bgUploading, setBgUploading] = useState(false);
  const [bgError, setBgError] = useState<string | null>(null);

  const [script, setScript] = useState("");
  const [source, setSource] = useState<ScriptSource>("topic");
  const [sourceValue, setSourceValue] = useState("");
  const [draftSeconds, setDraftSeconds] = useState(60);
  const [drafting, setDrafting] = useState(false);
  const [draftInfo, setDraftInfo] = useState<string | null>(null);
  const [draftError, setDraftError] = useState<string | null>(null);

  const [languages, setLanguages] = useState<string[]>(["English"]);
  const [translations, setTranslations] = useState<Record<string, string>>({});
  const [translating, setTranslating] = useState<string | null>(null);
  const [translateError, setTranslateError] = useState<string | null>(null);

  const [captions, setCaptions] = useState(true);
  const [making, setMaking] = useState(false);
  const [makeError, setMakeError] = useState<string | null>(null);
  const [jobs, setJobs] = useState<JobInfo[]>([]);
  const submittedIds = useRef<string[]>([]);
  const pollRef = useRef<number | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const list = await getProfiles();
      setProfiles(list);
      setProfileId((old) => (old === "" && list.length > 0 ? list[0].id : old));
    } catch (err) {
      setLoadError(errorText(err, "Could not load the presenters."));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const loadBackgrounds = useCallback(async () => {
    try {
      const list = await getBackgrounds();
      setBgFiles(list.custom);
      setCutoutAvailable(list.cutout_available);
    } catch {
      // The picker keeps the built-ins; uploads can be retried.
    }
  }, []);

  useEffect(() => {
    void loadBackgrounds();
  }, [loadBackgrounds]);

  const stopPoll = useCallback(() => {
    if (pollRef.current !== null) {
      window.clearInterval(pollRef.current);
      pollRef.current = null;
    }
  }, []);

  const refreshJobs = useCallback(async () => {
    try {
      const list = await getJobs();
      const mine = list.filter((j) => submittedIds.current.includes(j.id));
      setJobs(mine);
      if (!mine.some(isActive)) {
        stopPoll();
      }
    } catch {
      // Keep the last known list; the next poll may succeed.
    }
  }, [stopPoll]);

  const startPoll = useCallback(() => {
    if (pollRef.current === null) {
      pollRef.current = window.setInterval(() => void refreshJobs(), POLL_MS);
    }
  }, [refreshJobs]);

  useEffect(() => stopPoll, [stopPoll]);

  const profile = profiles.find((p) => p.id === profileId);
  const hasFootage = profile?.has_twin_footage === true;
  const readyPresenters = profiles.filter((p) => p.has_twin_footage);

  function selectPresenter(id: string) {
    setProfileId(id);
    setFootageError(null);
  }

  async function onCreate(ev: FormEvent) {
    ev.preventDefault();
    if (newPhoto === null || newName.trim() === "") {
      return;
    }
    setCreating(true);
    setCreateError(null);
    try {
      const result = await createPresenter(
        newName.trim(),
        newPhoto,
        newVoice ?? undefined,
      );
      setCreateNotice(
        result.voiceError === null
          ? null
          : `The presenter was created, but the voice sample failed: ${result.voiceError}`,
      );
      await load();
    } catch (err) {
      setCreateError(errorText(err, "The presenter could not be created."));
    } finally {
      setCreating(false);
    }
  }

  async function onUpload(file: File | undefined) {
    if (file === undefined || profile === undefined) {
      return;
    }
    setUploading(true);
    setFootageError(null);
    try {
      await uploadFootage(profile.id, file);
      setProfiles((old) =>
        old.map((p) => (p.id === profile.id ? { ...p, has_twin_footage: true } : p)),
      );
    } catch (err) {
      setFootageError(errorText(err, "The footage could not be uploaded."));
    } finally {
      setUploading(false);
    }
  }

  async function onUploadBackground(file: File | undefined) {
    if (file === undefined) {
      return;
    }
    setBgUploading(true);
    setBgError(null);
    try {
      const result = await uploadBackground(file);
      await loadBackgrounds();
      setBgMode(result.bg_mode);
    } catch (err) {
      setBgError(errorText(err, "The background could not be uploaded."));
    } finally {
      setBgUploading(false);
    }
  }

  async function onDraft() {
    setDrafting(true);
    setDraftError(null);
    try {
      const result = await draftScript(source, sourceValue, draftSeconds);
      setScript(result.text);
      setDraftInfo(`Written by ${result.engine} in ${result.seconds_taken.toFixed(1)} s.`);
    } catch (err) {
      setDraftError(errorText(err, "The script could not be written."));
    } finally {
      setDrafting(false);
    }
  }

  async function onToggleLanguage(language: string) {
    if (languages.includes(language)) {
      setLanguages((old) => old.filter((l) => l !== language));
      return;
    }
    setLanguages((old) => [...old, language]);
    setTranslating(language);
    setTranslateError(null);
    try {
      const result = await translateScript(script, language);
      setTranslations((old) => ({ ...old, [language]: result.text }));
    } catch (err) {
      setTranslateError(errorText(err, `Could not translate into ${language}.`));
      setLanguages((old) => old.filter((l) => l !== language));
    } finally {
      setTranslating(null);
    }
  }

  function textFor(language: string): string {
    return language === "English" ? script : (translations[language] ?? "");
  }

  async function onMake() {
    if (profile === undefined) {
      return;
    }
    setMaking(true);
    setMakeError(null);
    try {
      const created: JobInfo[] = [];
      for (const language of languages) {
        created.push(
          await submitJob({
            profileId: profile.id,
            text: textFor(language),
            mode,
            language,
            captions,
            ...(mode === "photo" ? { bgMode } : {}),
          }),
        );
      }
      submittedIds.current = created.map((j) => j.id);
      setJobs(created);
      await refreshJobs();
      startPoll();
    } catch (err) {
      setMakeError(errorText(err, "The video could not be started."));
    } finally {
      setMaking(false);
    }
  }

  if (loading) {
    return (
      <section className="page">
        <p>Loading the presenters. Please wait.</p>
      </section>
    );
  }
  if (loadError !== null) {
    return (
      <section className="page">
        <p className="error">Could not load the presenters: {loadError}</p>
        <button type="button" className="btn" onClick={() => void load()}>
          Try again
        </button>
      </section>
    );
  }

  if (profiles.length === 0) {
    return (
      <section className="page">
        <h1>Make a video</h1>
        <article className="card">
          <h2>Create your presenter</h2>
          <p className="hint">
            A presenter needs a name and a photo. A voice sample is optional;
            you can add one later.
          </p>
          <form noValidate onSubmit={(ev) => void onCreate(ev)}>
            <label htmlFor="new-presenter-name">Name</label>
            <input
              id="new-presenter-name"
              type="text"
              value={newName}
              onChange={(ev) => setNewName(ev.target.value)}
            />
            <label htmlFor="new-presenter-photo">Photo of the presenter (required)</label>
            <input
              id="new-presenter-photo"
              type="file"
              accept="image/*"
              onChange={(ev) => setNewPhoto(ev.target.files?.[0] ?? null)}
            />
            <label htmlFor="new-presenter-voice">Voice sample (optional)</label>
            <input
              id="new-presenter-voice"
              type="file"
              accept="audio/*,video/*"
              onChange={(ev) => setNewVoice(ev.target.files?.[0] ?? null)}
            />
            <button
              type="submit"
              className="btn btn-primary"
              disabled={
                creating || newName.trim() === "" || newPhoto === null
              }
            >
              {creating ? "Creating. Please wait." : "Create presenter"}
            </button>
            {createError !== null && <p className="error">{createError}</p>}
          </form>
        </article>
      </section>
    );
  }

  const words = wordCount(script);
  const missingTranslation = languages.some((l) => textFor(l).trim() === "");
  const canMake =
    profile !== undefined &&
    script.trim() !== "" &&
    languages.length > 0 &&
    !missingTranslation &&
    !making &&
    translating === null &&
    (mode === "photo" || (hasFootage && !uploading));
  const uploadedBackgrounds = bgFiles.filter((f) => !BUILTIN_FILES.has(f));
  const footagePicker = (
    <>
      <label htmlFor="footage">Footage of the presenter (MP4)</label>
      <input
        id="footage"
        type="file"
        accept="video/mp4"
        disabled={uploading || profile === undefined}
        onChange={(ev) => void onUpload(ev.target.files?.[0])}
      />
    </>
  );

  return (
    <section className="page">
      <h1>Make a video</h1>
      <p className="hint">Pick a presenter, write what you want to say, then make the video.</p>
      {createNotice !== null && <p className="error">{createNotice}</p>}

      <article className="card">
        <h2>Presenter</h2>
        <label htmlFor="presenter">Who is speaking</label>
        <select
          id="presenter"
          value={profileId}
          disabled={uploading}
          onChange={(ev) => selectPresenter(ev.target.value)}
        >
          {profiles.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}{p.has_twin_footage ? " (video ready)" : ""}
            </option>
          ))}
        </select>
      </article>

      <article className="card">
        <h2>Video format</h2>
        <label>
          <input
            type="radio"
            name="video-format"
            value="photo"
            checked={mode === "photo"}
            onChange={() => setMode("photo")}
          />{" "}
          Photo avatar
        </label>
        <label>
          <input
            type="radio"
            name="video-format"
            value="twin"
            checked={mode === "twin"}
            onChange={() => setMode("twin")}
          />{" "}
          Video Twin
        </label>
        {mode === "photo" ? (
          <p className="hint">Animate the presenter’s portrait.</p>
        ) : (
          <>
            <p className="hint">Use a video of the presenter with a new script.</p>
            {hasFootage ? (
              <>
                <p className="ok-line" role="status">Video Twin ready. The presenter’s footage is already attached.</p>
                <details>
                  <summary>Replace footage</summary>
                  {footagePicker}
                </details>
              </>
            ) : (
              <>
                <p className="hint">Upload a short MP4 of this presenter speaking.</p>
                {readyPresenters.length === 1 && (
                  <button
                    type="button"
                    className="btn"
                    disabled={uploading}
                    onClick={() => selectPresenter(readyPresenters[0].id)}
                  >
                    Use {readyPresenters[0].name}’s existing footage
                  </button>
                )}
                {readyPresenters.length > 1 && (
                  <p className="hint">Or choose a presenter marked “video ready” above.</p>
                )}
                {footagePicker}
              </>
            )}
            {uploading && <p className="hint" role="status">Uploading the footage. Please wait.</p>}
            {footageError !== null && <p className="error" role="alert">{footageError}</p>}
          </>
        )}
      </article>

      {mode === "photo" && (
        <article className="card">
          <h2>Background</h2>
          {!cutoutAvailable && (
            <p className="hint">
              Background cutout is not installed. Install it on the Setup page.
            </p>
          )}
          <div className="bg-grid">
            <label className="bg-option">
              <input
                type="radio"
                name="background"
                value={REAL_ROOM}
                checked={bgMode === REAL_ROOM}
                onChange={() => setBgMode(REAL_ROOM)}
              />
              <span className="bg-option-label">My own room (no change)</span>
            </label>
            {cutoutAvailable && BUILTIN_BACKGROUNDS.map((bg) => {
              const value = `custom:${bg.file}`;
              return (
                <label key={bg.file} className="bg-option">
                  <input
                    type="radio"
                    name="background"
                    value={value}
                    checked={bgMode === value}
                    onChange={() => setBgMode(value)}
                  />
                  <BackgroundThumb file={bg.file} />
                  <span className="bg-option-label">{bg.label}</span>
                </label>
              );
            })}
            {cutoutAvailable && uploadedBackgrounds.map((file) => {
              const value = `custom:${file}`;
              return (
                <label key={file} className="bg-option">
                  <input
                    type="radio"
                    name="background"
                    value={value}
                    checked={bgMode === value}
                    onChange={() => setBgMode(value)}
                  />
                  <BackgroundThumb file={file} />
                  <span className="bg-option-label">{plainFileName(file)}</span>
                </label>
              );
            })}
          </div>
          {cutoutAvailable && (
            <>
              <label htmlFor="background-upload">Upload a background</label>
              <input
                id="background-upload"
                type="file"
                accept="image/*,video/mp4"
                disabled={bgUploading}
                onChange={(ev) => void onUploadBackground(ev.target.files?.[0])}
              />
              <p className="hint">Photo, slide (as an image) or MP4 video.</p>
            </>
          )}
          {bgUploading && <p className="hint">Uploading the background. Please wait.</p>}
          {bgError !== null && <p className="error">{bgError}</p>}
        </article>
      )}

      <article className="card">
        <h2>Script</h2>
        <label htmlFor="script">What to say</label>
        <textarea
          id="script"
          rows={8}
          value={script}
          onChange={(ev) => setScript(ev.target.value)}
        />
        <p className="hint">
          {words} {words === 1 ? "word" : "words"} · about {lengthText(script)} at{" "}
          {WORDS_PER_MINUTE} words a minute
        </p>

        <h3>Write it for me</h3>
        <label htmlFor="draft-source">Where the script comes from</label>
        <select
          id="draft-source"
          value={source}
          onChange={(ev) => setSource(ev.target.value as ScriptSource)}
        >
          {(Object.keys(SOURCE_LABELS) as ScriptSource[]).map((s) => (
            <option key={s} value={s}>
              {SOURCE_LABELS[s]}
            </option>
          ))}
        </select>
        <label htmlFor="draft-value">
          {source === "topic" ? "Topic" : source === "url" ? "Web page link" : "My notes"}
        </label>
        <textarea
          id="draft-value"
          rows={3}
          value={sourceValue}
          onChange={(ev) => setSourceValue(ev.target.value)}
        />
        <label htmlFor="draft-length">Length</label>
        <select
          id="draft-length"
          value={draftSeconds}
          onChange={(ev) => setDraftSeconds(Number(ev.target.value))}
        >
          <option value={30}>30 seconds</option>
          <option value={60}>1 minute</option>
          <option value={120}>2 minutes</option>
        </select>
        <button
          type="button"
          className="btn"
          disabled={drafting || sourceValue.trim() === ""}
          onClick={() => void onDraft()}
        >
          {drafting ? "Writing. Please wait." : "Write it for me"}
        </button>
        {draftInfo !== null && <p className="ok-line">{draftInfo}</p>}
        {draftError !== null && <p className="error">{draftError}</p>}
      </article>

      <article className="card">
        <h2>Languages</h2>
        <div className="lang-grid">
          {LANGUAGES.map((language) => (
            <label key={language} className="check">
              <input
                type="checkbox"
                checked={languages.includes(language)}
                onChange={() => void onToggleLanguage(language)}
              />{" "}
              {language}
            </label>
          ))}
        </div>
        {translating !== null && (
          <p className="hint">Translating into {translating}. Please wait.</p>
        )}
        {translateError !== null && <p className="error">{translateError}</p>}
        {languages
          .filter((l) => l !== "English")
          .map((language) => (
            <div key={language}>
              <label htmlFor={`translation-${language}`}>{language} script</label>
              <textarea
                id={`translation-${language}`}
                rows={5}
                value={translations[language] ?? ""}
                onChange={(ev) =>
                  setTranslations((old) => ({ ...old, [language]: ev.target.value }))
                }
              />
            </div>
          ))}
      </article>

      <article className="card">
        <h2>Captions</h2>
        <label className="check">
          <input
            type="checkbox"
            checked={captions}
            onChange={(ev) => setCaptions(ev.target.checked)}
          />{" "}
          Burn captions into the video
        </label>
        {mode === "twin" && (
          <p className="hint">About 11 seconds of work per second of video on this PC.</p>
        )}
        <button
          type="button"
          className="btn btn-primary"
          disabled={!canMake}
          onClick={() => void onMake()}
        >
          {making ? "Starting. Please wait." : "Make video"}
        </button>
        {makeError !== null && <p className="error">{makeError}</p>}
      </article>

      {jobs.length > 0 && (
        <article className="card">
          <h2>Your videos</h2>
          <ul className="job-list">
            {jobs.map((job) => (
              <JobCard key={job.id} job={job} captions={captions} />
            ))}
          </ul>
        </article>
      )}
    </section>
  );
}
