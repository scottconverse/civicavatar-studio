import type { EngineStatus } from "../api";

const LABELS: Record<EngineStatus, string> = {
  ready: "Ready",
  not_ready: "Not ready",
  not_built: "Coming later",
};

export function statusLabel(status: EngineStatus): string {
  return LABELS[status];
}

export default function StatusBadge({ status }: { status: EngineStatus }) {
  return <span className={`badge badge-${status}`}>{LABELS[status]}</span>;
}
