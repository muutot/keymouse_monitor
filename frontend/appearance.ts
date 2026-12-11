type AppearanceStorage = Pick<Storage, "getItem">;

function savedStrength(
  storage: AppearanceStorage,
  current: string,
  legacy: string,
  fallback: number,
): number {
  const raw =
    storage.getItem("flowdesk-" + current) ??
    storage.getItem("input-" + current) ??
    storage.getItem("keymouse-" + legacy);
  if (raw === null || raw.trim() === "" || !Number.isFinite(Number(raw))) {
    return fallback;
  }
  return clampStrength(Number(raw));
}

function clampStrength(value: number): number {
  return Number.isFinite(value) ? Math.min(100, Math.max(0, value)) : 100;
}

export function readFrostedStrength(storage: AppearanceStorage): number {
  // Existing users who disabled frost must not have it re-enabled on upgrade.
  return savedStrength(
    storage,
    "frosted-strength",
    "frosted-strength",
    storage.getItem("keymouse-frosted") === "false" ||
      storage.getItem("flowdesk-frosted") === "false" ||
      storage.getItem("input-frosted") === "false"
      ? 0
      : 100,
  );
}

export function readBlurStrength(storage: AppearanceStorage): number {
  // Migrate the old combined slider without changing its initial appearance.
  // Once saved, background blur is independent of the grain preference.
  return savedStrength(
    storage,
    "blur-strength",
    "blur-strength",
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
