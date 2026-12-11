import { useCallback, useEffect, useState } from "react";
import { getSignins, type Signin } from "../api";

function stateText(row: Signin): string {
  if (!row.installed) {
    return "Not installed";
  }
  if (row.signed_in === true) {
    return "Installed and signed in";
  }
  if (row.signed_in === false) {
    return "Installed, not signed in";
  }
  return "Installed";
}

export default function SigninsPage() {
  const [rows, setRows] = useState<Signin[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const res = await getSignins();
      setRows(res.signins);
    } catch (err) {
      setLoadError(err instanceof Error ? err.message : "Could not load the sign-ins.");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function onCopy(row: Signin) {
    try {
      await navigator.clipboard.writeText(row.signin_command);
    } catch {
      // The command is shown on screen either way.
    }
    setCopied(row.engine);
  }

  return (
    <section className="page">
      <h1>Sign-ins</h1>
      <p className="hint">Optional. CivicAvatar works without any of these.</p>
      <p className="hint">
        These are cloud Writers. They use a program you already signed in to. CivicAvatar never asks for a key.
      </p>

      {loading && <p>Loading the sign-ins. Please wait.</p>}
      {loadError !== null && <p className="error">Could not load the sign-ins: {loadError}</p>}
      {!loading && loadError === null && rows.length === 0 && (
        <p className="hint">No sign-in Writers on this PC.</p>
      )}

      <ul className="signin-list">
        {rows.map((row) => (
          <li key={row.engine} className="card signin-row">
            <div className="signin-head">
              <strong>{row.label}</strong>
              <span className={row.installed ? "badge badge-ready" : "badge badge-not_ready"}>
                {stateText(row)}
              </span>
            </div>
            {!row.signed_in && row.installed && (
              <p className="hint">Test it on the Engines page to check the sign-in.</p>
            )}
            <div className="signin-command">
              <label htmlFor={`signin-${row.engine}`}>Sign in with this command</label>
              <div className="copy-box">
                <input
                  id={`signin-${row.engine}`}
                  type="text"
                  readOnly
                  value={row.signin_command}
                  onFocus={(ev) => ev.currentTarget.select()}
                />
                <button type="button" className="btn btn-small" onClick={() => void onCopy(row)}>
                  Copy
                </button>
              </div>
              {copied === row.engine && <p className="ok-line">Copied.</p>}
            </div>
            <p className="hint">{row.detail}</p>
          </li>
        ))}
      </ul>
    </section>
  );
}
