// Singleton themed tooltip replacing the browser's native `title` bubble.
// One delegated listener pair handles every [data-tip] element on the page
// (keyboard heatmap renders 100+ keys, the year heatmap 366 cells), so hover
// never touches React state. The bubble reuses the .fg-tip surface (same
// visual language as the dropdown menus); the React-rendered bar-chart tip
// has no data-visible attribute and stays unaffected by the hiding rule.
//
// Note: this module only runs in a real WebView (needs document); it is
// intentionally untested in the SSR vitest environment.

let host: HTMLDivElement | null = null;
let installed = false;

function ensureHost(): HTMLDivElement {
  if (host) return host;
  host = document.createElement("div");
  host.className = "fg-tip";
  host.setAttribute("role", "tooltip");
  host.dataset.visible = "0";
  document.body.appendChild(host);
  return host;
}

function show(text: string, rect: DOMRect): void {
  const el = ensureHost();
  el.textContent = text;
  // One-line bubble ≈ 32px tall: flip above the anchor when there is room,
  // clamp horizontally so translateX(-50%) never pokes out of the viewport.
  const x = Math.min(Math.max(rect.left + rect.width / 2, 96), window.innerWidth - 96);
  const up = rect.top > 44;
  el.style.left = `${x}px`;
  el.style.top = `${up ? rect.top - 38 : rect.bottom + 6}px`;
  el.dataset.visible = "1";
}

function hide(): void {
  if (host) host.dataset.visible = "0";
}

function onOver(event: MouseEvent): void {
  const target = event.target as Element | null;
  const el = target?.closest?.("[data-tip]") as HTMLElement | null;
  const text = el?.dataset.tip;
  if (text) show(text, el!.getBoundingClientRect());
  else hide();
}

export function installTip(): void {
  if (typeof document === "undefined" || installed) return;
  installed = true;
  document.addEventListener("mouseover", onOver, true);
  document.addEventListener("pointerdown", hide, true);
  window.addEventListener("blur", hide);
  window.addEventListener("resize", hide);
  window.addEventListener("scroll", hide, true);
}
