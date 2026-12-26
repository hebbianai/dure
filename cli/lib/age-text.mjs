/** How long before `nowMs` something was, in its largest whole unit: 40s, 12m,
 * 3h or 2d. A time ahead of this clock reads as 0s. */
export function ageText(sinceMs, nowMs = Date.now()) {
  const seconds = Math.max(0, Math.floor((nowMs - sinceMs) / 1000));
  for (const [unit, size] of [["d", 86_400], ["h", 3_600], ["m", 60]]) {
    if (seconds >= size) return `${Math.floor(seconds / size)}${unit}`;
  }
  return `${seconds}s`;
}
