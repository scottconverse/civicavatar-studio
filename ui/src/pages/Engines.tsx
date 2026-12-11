import { useCallback, useEffect, useState } from "react";
import {
  ApiError,
  getEngines,
  putEngineChoice,
  testEngine,
  type Engine,
  type EngineTestOk,
  type EngineTestResult,
  type EnginesResponse,
  type Job,
} from "../api";
import StatusBadge, { statusLabel } from "../components/StatusBadge";

const JOB_LABELS: Record<Job, string> = {
  writer: "Writer",
  voice: "Voice",
  face: "Face",
  ears: "Ears",
};

const CLOUD_HEADING = "Cloud (uses your own subscription; picked by hand only)";

function EngineRow({
  engine,
  state,
  onTest,
}: {
  engine: Engine;
  state: TestState;
  onTest: (engine: Engine) => void;
}) {
  return (
    <li className="engine-row">
      <div className="engine-head">
        <span className="engine-label">{engine.label}</span>
        <StatusBadge status={engine.status} />
        <button
          type="button"
          className="btn btn-small"
          disabled={engine.status !== "ready" || state.running}
          onClick={() => onTest(engine)}
        >
          Test
        </button>
      </div>
      {engine.status_detail !== "" && <p className="hint">{engine.status_detail}</p>}
      <TestPanel state={state} />
    </li>
  );
}

interface TestState {
  running: boolean;
  result?: EngineTestResult;
  notBuilt?: boolean;
  failed?: string;
}

function OutputView({ result }: { result: EngineTestOk }) {
  const url = result.output_url;
  if (url === null) {
    return null;
  }
  const lower = url.split("?")[0].toLowerCase();
  if (lower.endsWith(".wav")) {
    // Sound player for the test sentence.
    return (
      <div className="output">
        <audio controls src={url} aria-label="Test sound" />
        <a href={url}>Open the sound file</a>
      </div>
    );
  }
  if (lower.endsWith(".mp4") || lower.endsWith(".webm")) {
    return (
      <div className="output">
        <video controls src={url} aria-label="Test video" />
        <a href={url}>Open the video file</a>
      </div>
    );
  }
  if (lower.endsWith(".txt")) {
    return (
      <div className="output">
        <a href={url}>Open the test text</a>
      </div>
    );
  }
  return (
    <div className="output">
      <a href={url}>Open the test result</a>
    </div>
  );
}

function TestPanel({ state }: { state: TestState }) {
  if (state.running) {
    return <p className="hint">Running the test. Please wait.</p>;
  }
  if (state.notBuilt) {
    return <p className="hint">This test is not built yet.</p>;
  }
  if (state.failed !== undefined) {
    return <p className="error">The test could not run: {state.failed}</p>;
  }
  if (state.result === undefined) {
    return null;
  }
  if (!state.result.ok) {
    return <p className="error">The test failed: {state.result.error}</p>;
  }
  return (
    <div className="test-ok">
      <p className="ok-line">Worked in {state.result.seconds.toFixed(1)} s</p>
      <p>{state.result.summary}</p>
      <OutputView result={state.result} />
    </div>
  );
}

export default function EnginesPage() {
  const [data, setData] = useState<EnginesResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [choiceError, setChoiceError] = useState<string | null>(null);
  const [choiceBusy, setChoiceBusy] = useState<Job | null>(null);
  const [tests, setTests] = useState<Record<string, TestState>>({});

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      setData(await getEngines());
    } catch (err) {
      setLoadError(err instanceof Error ? err.message : "Could not load the engines.");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function onChoiceChange(job: Job, engine: string) {
    setChoiceBusy(job);
    setChoiceError(null);
    try {
      const res = await putEngineChoice(job, engine);
      setData((old) => (old === null ? old : { ...old, choices: res.choices }));
    } catch (err) {
      setChoiceError(err instanceof Error ? err.message : "Could not save the choice.");
    } finally {
      setChoiceBusy(null);
    }
  }

  async function onTest(engine: Engine) {
    setTests((old) => ({ ...old, [engine.id]: { running: true } }));
    try {
      const result = await testEngine(engine.id);
      setTests((old) => ({ ...old, [engine.id]: { running: false, result } }));
    } catch (err) {
      if (err instanceof ApiError && err.status === 501) {
        setTests((old) => ({ ...old, [engine.id]: { running: false, notBuilt: true } }));
      } else {
        setTests((old) => ({
          ...old,
          [engine.id]: {
            running: false,
            failed: err instanceof Error ? err.message : "Unknown error.",
          },
        }));
      }
    }
  }

  if (loading) {
    return <section className="page"><p>Loading the engines. Please wait.</p></section>;
  }
  if (loadError !== null) {
    return (
      <section className="page">
        <p className="error">Could not load the engines: {loadError}</p>
        <button type="button" className="btn" onClick={() => void load()}>
          Try again
        </button>
      </section>
    );
  }
  if (data === null) {
    return null;
  }

  return (
    <section className="page">
      <h1>Engines</h1>
      <p className="hint">
        Pick the engine for each job. Automatic uses engines on this PC only.
      </p>
      {choiceError !== null && <p className="error">Could not save the choice: {choiceError}</p>}
      <div className="cards">
        {data.jobs.map((job) => {
          const engines = data.engines.filter((e) => e.job === job);
          const localEngines = engines.filter((e) => e.where === "local");
          const cloudEngines = engines.filter((e) => e.where === "cloud");
          const selected = data.choices[job] ?? "auto";
          return (
            <article className="card" key={job} aria-label={`${JOB_LABELS[job]} engines`}>
              <h2>{JOB_LABELS[job]}</h2>
              <label htmlFor={`choice-${job}`}>Engine</label>
              <select
                id={`choice-${job}`}
                value={selected}
                disabled={choiceBusy === job}
                onChange={(ev) => void onChoiceChange(job, ev.target.value)}
              >
                <option value="auto">Automatic (engines on this PC only)</option>
                <optgroup label="On this PC">
                  {localEngines.map((engine) => (
                    <option key={engine.id} value={engine.id} disabled={!engine.built}>
                      {engine.label} — {statusLabel(engine.status)}
                    </option>
                  ))}
                </optgroup>
                {cloudEngines.length > 0 && (
                  <optgroup label={CLOUD_HEADING}>
                    {cloudEngines.map((engine) => (
                      <option key={engine.id} value={engine.id} disabled={!engine.built}>
                        {engine.label} — {statusLabel(engine.status)}
                      </option>
                    ))}
                  </optgroup>
                )}
              </select>
              <h3>All {JOB_LABELS[job].toLowerCase()} engines</h3>
              <ul className="engine-list">
                {localEngines.map((engine) => (
                  <EngineRow
                    key={engine.id}
                    engine={engine}
                    state={tests[engine.id] ?? { running: false }}
                    onTest={(e) => void onTest(e)}
                  />
                ))}
              </ul>
              {cloudEngines.length > 0 && (
                <>
                  <h3>{CLOUD_HEADING}</h3>
                  <ul className="engine-list">
                    {cloudEngines.map((engine) => (
                      <EngineRow
                        key={engine.id}
                        engine={engine}
                        state={tests[engine.id] ?? { running: false }}
                        onTest={(e) => void onTest(e)}
                      />
                    ))}
                  </ul>
                </>
              )}
            </article>
          );
        })}
      </div>
    </section>
  );
}
