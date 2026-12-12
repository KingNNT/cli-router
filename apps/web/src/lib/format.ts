/** Compact uptime: the two largest units, e.g. 3725 -> "1h 2m". */
export function formatUptime(totalSeconds: number): string {
  const s = Math.max(0, Math.floor(totalSeconds));
  const days = Math.floor(s / 86_400);
  const hours = Math.floor((s % 86_400) / 3600);
  const minutes = Math.floor((s % 3600) / 60);
  const seconds = s % 60;
  if (days > 0) return `${days}d ${hours}h`;
  if (hours > 0) return `${hours}h ${minutes}m`;
  if (minutes > 0) return `${minutes}m ${seconds}s`;
  return `${seconds}s`;
}

export function formatNumber(n: number): string {
  return n.toLocaleString("en-US");
}

export function formatDateTime(epochMs: number): string {
  return new Date(epochMs).toLocaleString("en-US");
}

/** Compact count: 950 -> "950", 1_234 -> "1.2K", 3_400_000 -> "3.4M". */
export function formatCompact(n: number): string {
  const abs = Math.abs(n);
  if (abs >= 1e9) return `${(n / 1e9).toFixed(1)}B`;
  if (abs >= 1e6) return `${(n / 1e6).toFixed(1)}M`;
  if (abs >= 1e3) return `${(n / 1e3).toFixed(1)}K`;
  return String(n);
}

export function formatCost(usd: number): string {
  if (usd !== 0 && Math.abs(usd) < 0.01) return `$${usd.toFixed(4)}`;
  return `$${usd.toFixed(2)}`;
}

/** Time until a reset, two largest units: 90_000_000 -> "1d 1h". */
export function formatDuration(ms: number): string {
  return formatUptime(Math.max(0, ms) / 1000);
}
