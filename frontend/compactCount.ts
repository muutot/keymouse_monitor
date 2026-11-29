const units = ["", "K", "M", "B", "T", "Q"] as const;

function formatCompact(count: number, significant: number): string {
  const rounded = Math.round(count);
  const magnitude = Math.abs(rounded);
  if (magnitude < 1000) return String(rounded);

  // Round in the original integer domain before scaling. Repeated division
  // can turn an exact half-step such as 1.235B into 1.234999…B.
  const quantum = 10 ** (Math.floor(Math.log10(magnitude)) - (significant - 1));
  const compactMagnitude = Math.round(magnitude / quantum) * quantum;
  const unit = Math.min(
    Math.floor(Math.log10(compactMagnitude) / 3),
    units.length - 1,
  );
  const value = Number((compactMagnitude / 1000 ** unit).toPrecision(significant));
  return (rounded < 0 ? "-" : "") + String(value) + units[unit];
}

/** Counts below 1K remain integers. Above that, keep at most three digits
 * across integer/fraction parts and omit insignificant fractional zeroes.
 * Units are promoted again after rounding (999.5K becomes 1M). maxChars
 * degrades precision step by step (1.23M → 1.2M → 1M) before callers would
 * have to clip the text.
 */
export function compactCount(count: number, maxChars = Infinity): string {
  if (!Number.isFinite(count)) return "—";
  for (const significant of [3, 2, 1]) {
    const text = formatCompact(count, significant);
    if (text.length <= maxChars) return text;
  }
  return formatCompact(count, 1);
}

/** Key faces only fit four characters next to their label; degrade precision
 * there instead of clipping, while tooltips keep the exact count. */
export function keyCapCount(count: number): string {
  return compactCount(count, 4);
}
