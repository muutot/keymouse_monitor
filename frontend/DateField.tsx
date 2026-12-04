import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ChevronLeft, ChevronRight } from "lucide-react";

const WEEKDAYS = ["一", "二", "三", "四", "五", "六", "日"];

function ymd(d: Date): string {
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

/** Theme-native date picker replacing <input type="date"> (whose calendar is
 *  drawn by the OS and ignores our theme). Layout mirrors the custom-range
 *  dialog: label text, field trigger, portaled month grid, Monday start,
 *  `max` clamped. Keeps a hidden input[name] so the surrounding FormData
 *  form keeps working untouched. */
export function DateField({
  name,
  value,
  max,
  ariaLabel,
}: {
  name: string;
  value: string;
  max?: string;
  ariaLabel: string;
}) {
  const [open, setOpen] = useState(false);
  const [picked, setPicked] = useState(value);
  // `picked` must follow external value changes (e.g. the parent resetting
  // the range on open); reading it only at mount left stale dates behind.
  useEffect(() => {
    setPicked(value);
  }, [value]);
  const [view, setView] = useState(() => {
    const [y, m] = value.split("-").map(Number);
    return { y: y || new Date().getFullYear(), m: m || new Date().getMonth() + 1 };
  });
  const boxRef = useRef<HTMLDivElement>(null);
  const popRef = useRef<HTMLDivElement>(null);
  const trigRef = useRef<HTMLButtonElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number; up: boolean } | null>(null);
  // A native <dialog> opened with showModal() lives in the browser's top
  // layer, which sits above every normal document node regardless of
  // z-index. Portal the calendar into that same dialog so it paints above
  // the dialog content instead of being dimmed behind the modal backdrop.
  // Resolve the target in an effect (not during render) so the trigger ref
  // is guaranteed to be mounted.
  const [portalTarget, setPortalTarget] = useState<HTMLElement | null>(null);

  const place = () => {
    const box = trigRef.current?.getBoundingClientRect();
    if (!box) return;
    const gridH = 300;
    const up = box.bottom + 8 + gridH > window.innerHeight;
    setPos({
      left: Math.min(Math.max(box.left, 8), window.innerWidth - 268),
      top: up ? box.top - gridH - 8 : box.bottom + 8,
      up,
    });
  };

  useEffect(() => {
    if (!open) return;
    setPortalTarget(trigRef.current?.closest("dialog") ?? document.body);
    place();
    const onDown = (e: PointerEvent) => {
      const t = e.target as Node;
      if (!boxRef.current?.contains(t) && !popRef.current?.contains(t)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("pointerdown", onDown);
    document.addEventListener("keydown", onKey);
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    return () => {
      document.removeEventListener("pointerdown", onDown);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
    };
  }, [open]);

  // Month grid: leading blanks pad to Monday, trailing days fill the last row.
  const first = new Date(view.y, view.m - 1, 1);
  const lead = (first.getDay() + 6) % 7;
  const daysInMonth = new Date(view.y, view.m, 0).getDate();
  const cells: (number | null)[] = [
    ...Array.from({ length: lead }, () => null),
    ...Array.from({ length: daysInMonth }, (_, i) => i + 1),
  ];
  const maxDate = max ?? "9999-12-31";
  const viewISO = (day: number) => `${view.y}-${String(view.m).padStart(2, "0")}-${String(day).padStart(2, "0")}`;

  const grid = open ? (
    <div
      ref={popRef}
      className="app-sort-menu portal fg-datepicker"
      role="dialog"
      aria-label={ariaLabel}
      style={{ left: pos?.left ?? 0, top: pos?.top ?? 0 }}
    >
      <div className="fg-datepicker-head">
        <button
          type="button"
          aria-label="上一月"
          onClick={() =>
            setView((v) => (v.m === 1 ? { y: v.y - 1, m: 12 } : { ...v, m: v.m - 1 }))
          }
        >
          <ChevronLeft size={13} />
        </button>
        <span>
          {view.y} 年 {view.m} 月
        </span>
        <button
          type="button"
          aria-label="下一月"
          onClick={() =>
            setView((v) => (v.m === 12 ? { y: v.y + 1, m: 1 } : { ...v, m: v.m + 1 }))
          }
        >
          <ChevronRight size={13} />
        </button>
      </div>
      <div className="fg-datepicker-week">
        {WEEKDAYS.map((w) => (
          <i key={w}>{w}</i>
        ))}
      </div>
      <div className="fg-datepicker-grid">
        {cells.map((day, i) =>
          day === null ? (
            <span key={`p${i}`} />
          ) : (
            <button
              type="button"
              key={day}
              className={
                viewISO(day) === picked ? "selected" : viewISO(day) > maxDate ? "disabled" : ""
              }
              disabled={viewISO(day) > maxDate}
              onClick={() => {
                setPicked(viewISO(day));
                setOpen(false);
              }}
            >
              {day}
            </button>
          ),
        )}
      </div>
    </div>
  ) : null;

  return (
    <div ref={boxRef} className="fg-datefield">
      <button
        type="button"
        ref={trigRef}
        className="fg-datefield-trigger"
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={ariaLabel}
        onClick={() => setOpen((v) => !v)}
      >
        {picked || value || "选择日期"}
      </button>
      {/* Hidden input keeps the FormData contract of the surrounding form. */}
      <input type="hidden" name={name} value={picked} />
      {grid && portalTarget && createPortal(grid, portalTarget)}
    </div>
  );
}
