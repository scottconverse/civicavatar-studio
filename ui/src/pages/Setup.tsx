import { useCallback, useEffect, useState } from "react";
import {
  cancelSetup,
  getEngines,
  getHardware,
  getSettings,
  getSetupChecks,
  getSetupPlan,
  getSetupStatus,
  getUpdate,
  putSettings,
  startSetup,
  type EnginesResponse,
  type Hardware,
  type Job,
  type Settings,
  type SetupCheck,
  type SetupItem,
  type SetupItemsResponse,
  type UpdateInfo,
} from "../api";
import StatusBadge from "../components/StatusBadge";

const SERVICE_LABELS = {
  gufo: "Gufo",
  ollama: "Ollama",
  flashhead_python: "FlashHead",
} as const;

type ServiceKey = keyof typeof SERVICE_LABELS;

const JOB_LABELS: Record<Job, string> = {
  writer: "Writer",
  voice: "Voice",
  face: "Face",
  ears: "Ears",
};

function osLabel(os: string): string {
  return os === "windows" ? "Windows" : os;
}

function gpuMemory(vramGb: number | null): string {
  if (vramGb === null || vramGb <= 0) {
    return "shared memory";
  }
  return `${vramGb} GB`;
}

function formatBytes(bytes: number): string {
  if (bytes <= 0) {
    return "0 MB";
  }
  const gb = bytes / 1_000_000_000;
  if (gb >= 1) {
    return `${gb.toFixed(1)} GB`;
  }
  return `${Math.max(1, Math.round(bytes / 1_000_000))} MB`;
}

const ITEM_STATE_LABELS: Record<string, string> = {
  missing: "Not downloaded",
  "present-ok": "Ready",
  "present-bad-hash": "Wrong file",
  downloading: "Downloading",
  done: "Ready",
  failed: "Failed",
  cancelled: "Cancelled",
  skipped: "Not published yet",
  external: "Separate install",
};

function itemStateLine(item: SetupItem): string {
  if (item.message !== undefined && item.message !== "") {
    return item.message;
  }
  if (item.state === "downloading" && item.bytes_total > 0) {
    return `${formatBytes(item.bytes_done)} of ${formatBytes(item.bytes_total)}`;
  }
  if (item.state === "downloading") {
    return "Starting";
  }
  return "";
}

interface SetupPageProps {
  /** The saved "Check for new versions" setting, shared with the app shell. */
  updateCheckOn: boolean;
  /** The newest update result, shared with the app shell (banner). */
  update: UpdateInfo | null;
  /** Save the setting and share the new value with the app shell. */
  onUpdateCheckChange: (on: boolean) => void;
  /** Share a "Check now" result with the app shell. */
  onUpdate: (info: UpdateInfo | null) => void;
}

export default function SetupPage({
  updateCheckOn,
  update,
  onUpdateCheckChange,
  onUpdate,
}: SetupPageProps) {
  const [hardware, setHardware] = useState<Hardware | null>(null);
  const [engines, setEngines] = useState<EnginesResponse | null>(null);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [saving, setSaving] = useState(false);
  const [checking, setChecking] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [checks, setChecks] = useState<SetupCheck[] | null>(null);
  const [plan, setPlan] = useState<SetupItemsResponse | null>(null);
  const [setupError, setSetupError] = useState<string | null>(null);
  const [setupBusy, setSetupBusy] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [hw, en, st] = await Promise.all([getHardware(), getEngines(), getSettings()]);
      setHardware(hw);
      setEngines(en);
      setSettings(st);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not check this PC.");
    } finally {
      setLoading(false);
    }
  }, []);

  const loadSetup = useCallback(async () => {
    setSetupError(null);
    try {
      const [c, p] = await Promise.all([getSetupChecks(), getSetupPlan()]);
      setChecks(c);
      setPlan(p);
    } catch (err) {
      setSetupError(
        err instanceof Error ? err.message : "Could not check the downloads.",
      );
    }
  }, []);

  useEffect(() => {
    void load();
    void loadSetup();
  }, [load, loadSetup]);

  const refreshProgress = useCallback(async () => {
    const status = await getSetupStatus();
    setPlan(status);
    if (!status.running) {
      setEngines(await getEngines());
    }
  }, []);

  // While a download runs, ask for progress once a second.
  useEffect(() => {
    if (plan?.running !== true) {
      return;
    }
    let refreshing = false;
    const timer = window.setInterval(() => {
      if (refreshing) return;
      refreshing = true;
      refreshProgress()
        .catch((err: unknown) =>
          setSetupError(
            err instanceof Error ? err.message : "Could not read the download progress.",
          ),
        )
        .finally(() => {
          refreshing = false;
        });
    }, 1000);
    return () => window.clearInterval(timer);
  }, [plan?.running, refreshProgress]);

  const startDownload = useCallback(async () => {
    setSetupBusy(true);
    setSetupError(null);
    try {
      await startSetup();
      await refreshProgress();
    } catch (err) {
      setSetupError(
        err instanceof Error ? err.message : "Could not start the download.",
      );
    } finally {
      setSetupBusy(false);
    }
  }, [refreshProgress]);

  const stopDownload = useCallback(async () => {
    try {
      await cancelSetup();
    } catch (err) {
      setSetupError(
        err instanceof Error ? err.message : "Could not cancel the download.",
      );
    }
  }, []);

  // v1.0 runs on one graphics chip only. A failed pre-check blocks the
  // download, and the server enforces the same rule.
  const blockedByCheck = checks?.some((check) => check.level === "fail") ?? false;

  const setUpdateCheck = useCallback(
    async (on: boolean) => {
      setSaving(true);
      try {
        const saved = await putSettings(on);
        setSettings(saved);
        onUpdateCheckChange(saved.update_check);
        if (!on) {
          onUpdate(null);
        }
      } catch (err) {
        setError(err instanceof Error ? err.message : "Could not save the setting.");
      } finally {
        setSaving(false);
      }
    },
    [onUpdate, onUpdateCheckChange],
  );

  const checkNow = useCallback(async () => {
    setChecking(true);
    try {
      onUpdate(await getUpdate(true));
    } catch (err) {
      onUpdate({
        enabled: true,
        current: "",
        newer: false,
        error: err instanceof Error ? err.message : "Could not check for updates.",
      });
    } finally {
      setChecking(false);
    }
  }, [onUpdate]);
  let updateLine: string | null = null;
  if (update !== null) {
    if (update.error !== null) {
      updateLine = `Could not check for updates. ${update.error}`;
    } else if (update.newer && update.latest !== undefined) {
      updateLine = `CivicAvatar ${update.latest} is out. You have ${update.current}.`;
    } else {
      updateLine = `You have the newest version (${update.current}).`;
    }
  }

  return (
    <section className="page">
      <h1>Setup</h1>
      <p className="hint">This page shows what this PC has and what each engine can do here.</p>
      <button type="button" className="btn" disabled={loading} onClick={() => void load()}>
        {loading ? "Checking. Please wait." : "Check again"}
      </button>
      {error !== null && <p className="error">Could not check this PC: {error}</p>}

      <article className="card">
        <h2>Updates</h2>
        <label className="check-line">
          <input
            type="checkbox"
            checked={updateCheckOn}
            disabled={saving || settings === null}
            onChange={(e) => void setUpdateCheck(e.target.checked)}
          />
          Check for new versions
        </label>
        <p className="hint">
          Once a day the app asks GitHub for the newest version number. It sends nothing about you.
        </p>
        {updateCheckOn && (
          <button type="button" className="btn" disabled={checking} onClick={() => void checkNow()}>
            {checking ? "Checking. Please wait." : "Check now"}
          </button>
        )}
        {updateLine !== null && <p className="ok-line">{updateLine}</p>}
      </article>

      {hardware !== null && (
        <>
          <article className="card">
            <h2>This PC</h2>
            <dl className="facts">
              <dt>System</dt>
              <dd>{osLabel(hardware.os)}</dd>
              <dt>CPU</dt>
              <dd>{hardware.cpu}</dd>
              <dt>Memory</dt>
              <dd>{hardware.ram_gb} GB</dd>
              {hardware.gpus.map((gpu, i) => (
                <div key={`${gpu.name}-${i}`} className="gpu-pair">
                  <dt>Graphics card {i + 1}</dt>
                  <dd>
                    {gpu.name} ({gpuMemory(gpu.vram_gb)}, {gpu.vendor})
                  </dd>
                </div>
              ))}
            </dl>
          </article>

          <article className="card">
            <h2>Services</h2>
            <ul className="service-list" aria-label="Services">
              {(Object.keys(SERVICE_LABELS) as ServiceKey[]).map((key) => (
                <li key={key}>
                  <span>{SERVICE_LABELS[key]}</span>
                  <span className={hardware.services[key] ? "badge badge-ready" : "badge badge-not_ready"}>
                    {hardware.services[key] ? "Ready" : "Not found"}
                  </span>
                </li>
              ))}
            </ul>
          </article>
        </>
      )}

      <article className="card">
        <h2>Download engines and models</h2>
        <p className="hint">
          Setup downloads the files this PC needs, checks each one, and resumes a download that
          stopped early. It never installs anything system-wide.
        </p>
        {setupError !== null && <p className="error">{setupError}</p>}

        {checks !== null && (
          <ul className="check-list" aria-label="Pre-checks">
            {checks.map((check) => (
              <li key={check.id} className={`check-${check.level}`}>
                <span>{check.label}</span>
                <span>{check.detail}</span>
              </li>
            ))}
          </ul>
        )}

        {plan !== null && (
          <>
            <div className="setup-total">
              <progress
                value={plan.done_bytes}
                max={Math.max(plan.total_bytes, 1)}
                aria-label="Total download progress"
              />
              <span>
                {formatBytes(plan.done_bytes)} of {formatBytes(plan.total_bytes)}
              </span>
            </div>
            <ul className="setup-list" aria-label="Download items">
              {plan.items.map((item) => {
                const pct =
                  item.bytes_total > 0
                    ? Math.min(100, Math.round((item.bytes_done / item.bytes_total) * 100))
                    : 0;
                return (
                  <li key={item.id}>
                    <div className="setup-item-line">
                      <span>{item.id}</span>
                      <span>{formatBytes(item.bytes_total)}</span>
                      <span className={`setup-state setup-${item.state}`}>
                        {ITEM_STATE_LABELS[item.state] ?? item.state}
                      </span>
                    </div>
                    {itemStateLine(item) !== "" && (
                      <div className="setup-item-detail">{itemStateLine(item)}</div>
                    )}
                    {item.state === "downloading" && (
                      <progress value={pct} max={100} aria-label={`${item.id} progress`} />
                    )}
                  </li>
                );
              })}
            </ul>
            <div className="setup-actions">
              <button
                type="button"
                className="btn"
                disabled={plan.running || setupBusy || blockedByCheck}
                onClick={() => void startDownload()}
              >
                Start download
              </button>
              <button
                type="button"
                className="btn"
                disabled={!plan.running}
                onClick={() => void stopDownload()}
              >
                Cancel
              </button>
            </div>
          </>
        )}
      </article>

      {engines !== null && (
        <article className="card">
          <h2>All engines</h2>
          <table className="engine-table">
            <thead>
              <tr>
                <th>Engine</th>
                <th>Job</th>
                <th>Where</th>
                <th>Status</th>
              </tr>
            </thead>
            <tbody>
              {engines.engines.map((engine) => (
                <tr key={engine.id}>
                  <td>{engine.label}</td>
                  <td>{JOB_LABELS[engine.job] ?? engine.job}</td>
                  <td>{engine.where === "local" ? "This PC" : "Cloud"}</td>
                  <td>
                    <StatusBadge status={engine.status} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </article>
      )}
    </section>
  );
}
