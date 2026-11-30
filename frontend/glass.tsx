// Analytic rounded-rectangle normal, neutral center and curved edge band.
// Snell refraction (air -> glass, IOR 1.5) stays confined to the rim.
export function edgeNormal(
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
  band: number,
): [number, number] {
  const px = x - w / 2,
    py = y - h / 2,
    qx = Math.abs(px) - (w / 2 - r),
    qy = Math.abs(py) - (h / 2 - r);
  const ox = Math.max(qx, 0),
    oy = Math.max(qy, 0),
    outside = Math.hypot(ox, oy);
  const distance = outside + Math.min(Math.max(qx, qy), 0) - r;
  if (distance > 0 || distance < -band) return [128, 128];
  const nx = outside > 0 ? ox / outside : qx > qy ? 1 : 0,
    ny = outside > 0 ? oy / outside : qy >= qx ? 1 : 0;
  const t = Math.max(0, Math.min(1, 1 + distance / band));
  const incident = Math.asin(t * t * 0.85);
  const bend = incident - Math.asin(Math.sin(incident) / 1.5);
  const amount = Math.sin(bend) * 2;
  return [
    Math.round(128 + Math.sign(px) * nx * 120 * amount),
    Math.round(128 + Math.sign(py) * ny * 120 * amount),
  ];
}
