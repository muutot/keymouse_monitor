type AppearanceStorage = Pick<Storage, "getItem">;

function clampStrength(value: number): number {
  return Number.isFinite(value) ? Math.min(100, Math.max(0, value)) : 100;
}

function readStrength(
  storage: AppearanceStorage,
  key: string,
  fallback: number,
): number {
  const saved = storage.getItem(key);
  return saved !== null && saved.trim() !== "" && Number.isFinite(Number(saved))
    ? clampStrength(Number(saved))
    : fallback;
}

export function readFrostedStrength(storage: AppearanceStorage): number {
  // Existing users who disabled frost must not have it re-enabled on upgrade.
  return readStrength(
    storage,
    "keymouse-frosted-strength",
    storage.getItem("keymouse-frosted") === "false" ? 0 : 100,
  );
}

export function readBlurStrength(storage: AppearanceStorage): number {
  // Migrate the old combined slider without changing its initial appearance.
  // Once saved, background blur is independent of the grain preference.
  return readStrength(
    storage,
    "keymouse-blur-strength",
    readFrostedStrength(storage),
  );
}

export function blurOptics(strength: number) {
  const amount = clampStrength(strength) / 100;
  return {
    blur: `${(32 * amount).toFixed(2)}px`,
    blurSoft: `${(14.4 * amount).toFixed(2)}px`,
    blurHeavy: `${(40 * amount).toFixed(2)}px`,
  };
}

export function frostedOptics(strength: number) {
  const amount = clampStrength(strength) / 100;
  // Scale the actual SVG opacity, removing the card image entirely at zero.
  // This only controls surface grain, never backdrop blur.
  const grain = `<svg viewBox='0 0 180 180' xmlns='http://www.w3.org/2000/svg'><filter id='n'><feTurbulence type='fractalNoise' baseFrequency='.85' numOctaves='3' stitchTiles='stitch'/></filter><rect width='100%' height='100%' filter='url(#n)' opacity='${(0.13 * amount).toFixed(4)}'/></svg>`;
  return {
    noise: (0.075 * amount).toFixed(4),
    grainImage:
      amount === 0
        ? "none"
        : `url("data:image/svg+xml,${encodeURIComponent(grain)}")`,
  };
}
