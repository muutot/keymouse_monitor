import { useEffect, useState } from "react";
import type { RefObject } from "react";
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
export default function GlassOptics({
  target,
  enabled = true,
}: {
  target: RefObject<HTMLDivElement | null>;
  enabled?: boolean;
}) {
  const [map, setMap] = useState<{
    url: string;
    width: number;
    height: number;
  } | null>(null);
  useEffect(() => {
    const el = target.current;
    if (!el || !enabled) return;
    const update = () => {
      const w = Math.ceil(el.clientWidth),
        h = Math.ceil(el.clientHeight);
      if (w < 1 || h < 1) return;
      const canvas = document.createElement("canvas");
      canvas.width = w;
      canvas.height = h;
      const ctx = canvas.getContext("2d");
      if (!ctx) return;
      const image = ctx.createImageData(w, h);
      for (let y = 0; y < h; y++)
        for (let x = 0; x < w; x++) {
          const [r, g] = edgeNormal(x + 0.5, y + 0.5, w, h, 14, 7);
          const offset = (y * w + x) * 4;
          image.data[offset] = r;
          image.data[offset + 1] = g;
          image.data[offset + 2] = 128;
          image.data[offset + 3] = 255;
        }
      ctx.putImageData(image, 0, 0);
      setMap({ url: canvas.toDataURL(), width: w, height: h });
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(el);
    return () => observer.disconnect();
  }, [target, enabled]);
  return (
    <svg className="optics" aria-hidden="true">
      <defs>
        <filter
          id="glass-refraction"
          x="0"
          y="0"
          width="100%"
          height="100%"
          colorInterpolationFilters="sRGB"
        >
          {map && (
            <>
              <feImage
                href={map.url}
                x="0"
                y="0"
                width={map.width}
                height={map.height}
                preserveAspectRatio="none"
                result="normal"
              />
              <feDisplacementMap
                in="SourceGraphic"
                in2="normal"
                scale="9"
                xChannelSelector="R"
                yChannelSelector="G"
              />
            </>
          )}
        </filter>
      </defs>
    </svg>
  );
}
