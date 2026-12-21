import { useCallback, useEffect, useRef, useState } from "react";
import { getHealth, getSettings, getSetupPlan, getUpdate, type UpdateInfo } from "./api";
import EnginesPage from "./pages/Engines";
import MakeVideoPage from "./pages/MakeVideo";
import SigninsPage from "./pages/Signins";
import SetupPage from "./pages/Setup";

export type TabId = "make" | "engines" | "signins" | "setup";

const TABS: { id: TabId; label: string }[] = [
  { id: "make", label: "Make a video" },
  { id: "engines", label: "Engines" },
  { id: "signins", label: "Sign-ins" },
  { id: "setup", label: "Setup" },
];

function tabFromHash(): TabId | undefined {
  return TABS.find(({ id }) => window.location.hash === `#${id}`)?.id;
}

const TEXT_SIZE_KEY = "civicavatar-text-size";
const TEXT_SIZES = [18, 20, 22, 24, 26, 28] as const;
const DEFAULT_TEXT_SIZE = 20;

function readTextSize(): number {
  try {
    const raw = localStorage.getItem(TEXT_SIZE_KEY);
    const value = raw === null ? NaN : Number(raw);
    if (TEXT_SIZES.includes(value as (typeof TEXT_SIZES)[number])) {
      return value;
    }
  } catch {
    // localStorage can be unavailable; fall back to the default.
  }
  return DEFAULT_TEXT_SIZE;
}

const DISMISS_KEY = "civicavatar-update-dismissed";

function readDismissed(): string | null {
  try {
    return localStorage.getItem(DISMISS_KEY);
  } catch {
    return null;
  }
}

export default function App() {
  const [tab, setTab] = useState<TabId>(() => tabFromHash() ?? "make");
  // True once the person has picked a page; the first-run redirect never
  // overrides a choice they made.
  const pickedTabRef = useRef(tabFromHash() !== undefined);
  const [textSize, setTextSize] = useState<number>(readTextSize);
  const [updateCheckOn, setUpdateCheckOn] = useState<boolean | null>(null);
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [dismissedVersion, setDismissedVersion] = useState<string | null>(readDismissed);
  // The server's own version from /api/health. Falls back to the version the
  // build read from Cargo.toml while the request runs.
  const [serverVersion, setServerVersion] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    void (async () => {
      try {
        const health = await getHealth();
        if (alive && health.version !== "") {
          setServerVersion(health.version);
        }
      } catch {
        // Keep the build-time version when health cannot be read.
      }
    })();
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => {
    function followHash() {
      const requested = tabFromHash();
      if (requested !== undefined) {
        pickedTabRef.current = true;
        setTab(requested);
      }
    }
    window.addEventListener("hashchange", followHash);
    return () => window.removeEventListener("hashchange", followHash);
  }, []);

  // First run: when required parts are missing, open on Setup so the person
  // sees what to download. A failed plan request leaves the app on its page.
  useEffect(() => {
    let alive = true;
    void (async () => {
      try {
        const plan = await getSetupPlan();
        if (!alive || pickedTabRef.current) {
          return;
        }
        const missing = plan.items.some(
          (item) =>
            item.required &&
            (item.state === "missing" || item.state === "present-bad-hash"),
        );
        if (missing) {
          setTab("setup");
        }
      } catch {
        // No plan is not an error worth a line; keep the default page.
      }
    })();
    return () => {
      alive = false;
    };
  }, []);

  // Read the setting once. Until it is known, nothing is fetched.
  useEffect(() => {
    let alive = true;
    void (async () => {
      try {
        const settings = await getSettings();
        if (alive) {
          setUpdateCheckOn(settings.update_check);
        }
      } catch {
        if (alive) {
          setUpdateCheckOn(false);
        }
      }
    })();
    return () => {
      alive = false;
    };
  }, []);

  // The update check runs only when the person turned it on. Off means the
  // UI does not even ask /api/update. Turning it on checks again, so the
  // banner can appear after saving in Setup without a reload.
  useEffect(() => {
    if (updateCheckOn !== true) {
      setUpdate(null);
      return;
    }
    let alive = true;
    void (async () => {
      try {
        const info = await getUpdate();
        if (alive) {
          setUpdate(info);
        }
      } catch {
        // A missing update notice is not worth an error line.
      }
    })();
    return () => {
      alive = false;
    };
  }, [updateCheckOn]);

  const dismiss = useCallback(() => {
    if (update?.latest === undefined) {
      return;
    }
    try {
      localStorage.setItem(DISMISS_KEY, update.latest);
    } catch {
      // Best effort; the banner still hides for this session.
    }
    setDismissedVersion(update.latest);
  }, [update]);


  // Apply the text size to the root so every rem-based size follows it.
  useEffect(() => {
    document.documentElement.style.fontSize = `${textSize}px`;
    try {
      localStorage.setItem(TEXT_SIZE_KEY, String(textSize));
    } catch {
      // Persisting is best effort.
    }
  }, [textSize]);

  const sizeIndex = TEXT_SIZES.indexOf(textSize as (typeof TEXT_SIZES)[number]);
  const index = sizeIndex === -1 ? TEXT_SIZES.indexOf(DEFAULT_TEXT_SIZE) : sizeIndex;

  return (
    <div className="app">
      {update !== null &&
        update.newer &&
        update.latest !== undefined &&
        update.latest !== dismissedVersion && (
        <div className="update-banner" role="status">
          <span>
            CivicAvatar {update.latest} is out. You have {update.current}.
          </span>
          {update.url !== undefined && (
            <a href={update.url} target="_blank" rel="noopener noreferrer">
              See what&apos;s new
            </a>
          )}
          <button type="button" className="btn btn-small" onClick={dismiss}>
            Dismiss
          </button>
        </div>
      )}
      <header>
        <div className="brand">
          CivicAvatar Studio <span className="version">v{serverVersion ?? __APP_VERSION__}</span>
        </div>
        <nav className="tabs" aria-label="Pages">
          <a href="/" className="btn btn-small">Back to Studio</a>
          {TABS.map((t) => (
            <button
              key={t.id}
              type="button"
              className={tab === t.id ? "tab active" : "tab"}
              aria-pressed={tab === t.id}
              onClick={() => {
                pickedTabRef.current = true;
                setTab(t.id);
              }}
            >
              {t.label}
            </button>
          ))}
        </nav>
        <div className="text-size" role="group" aria-label="Text size">
          <span>Text size</span>
          <button
            type="button"
            className="btn btn-small"
            aria-label="Smaller text"
            disabled={index <= 0}
            onClick={() => setTextSize(TEXT_SIZES[index - 1])}
          >
            A-
          </button>
          <button
            type="button"
            className="btn btn-small"
            aria-label="Bigger text"
            disabled={index >= TEXT_SIZES.length - 1}
            onClick={() => setTextSize(TEXT_SIZES[index + 1])}
          >
            A+
          </button>
        </div>
      </header>
      <main>
        {tab === "make" && <MakeVideoPage />}
        {tab === "engines" && <EnginesPage />}
        {tab === "signins" && <SigninsPage />}
        {tab === "setup" && (
          <SetupPage
            updateCheckOn={updateCheckOn ?? false}
            update={update}
            onUpdateCheckChange={setUpdateCheckOn}
            onUpdate={setUpdate}
          />
        )}
      </main>
    </div>
  );
}
