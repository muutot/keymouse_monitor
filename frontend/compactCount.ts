const units = ["", "K", "M", "B", "T", "Q"] as const;

/** Counts below 1K remain integers. Above that, keep at most three digits
 * across integer/fraction parts and omit insignificant fractional zeroes.
 * Units are promoted again after rounding (999.5K becomes 1M).
 */
export function compactCount(count: number): string {
  if (!Number.isFinite(count)) return "—";
  const rounded = Math.round(count);
  const magnitude = Math.abs(rounded);
  if (magnitude < 1000) return String(rounded);

  // Round in the original integer domain before scaling. Repeated division
  // can turn an exact half-step such as 1.235B into 1.234999…B.
  const quantum = 10 ** (Math.floor(Math.log10(magnitude)) - 2);
  const compactMagnitude = Math.round(magnitude / quantum) * quantum;
  const unit = Math.min(
    Math.floor(Math.log10(compactMagnitude) / 3),
    units.length - 1,
  );
  const value = Number((compactMagnitude / 1000 ** unit).toPrecision(3));
  return (rounded < 0 ? "-" : "") + String(value) + units[unit];
}
