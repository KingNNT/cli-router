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

/** Compact count: 950 -> "950", 1_234 -> "1.2K", 999_999 -> "1.0M". */
export function formatCompact(n: number): string {
  const units: [number, string][] = [
    [1e9, "B"],
    [1e6, "M"],
    [1e3, "K"],
  ];
  for (const [i, [size, suffix]] of units.entries()) {
    if (Math.abs(n) < size) continue;
    const rounded = Number((n / size).toFixed(1));
    const prev = units[i - 1];
    if (Math.abs(rounded) >= 1000 && prev)
      return `${(n / prev[0]).toFixed(1)}${prev[1]}`;
    return `${rounded.toFixed(1)}${suffix}`;
  }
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
