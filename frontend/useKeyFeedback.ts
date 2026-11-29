import { useEffect, useRef } from "react";
import type { RefObject } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
const desktop = isTauri();
import { createKeyAnimator, keyForCode } from "./keyFeedback";

// Serialize subscription commands, including StrictMode cleanup/remount.
let commands = Promise.resolve();
function setEnabled(enabled: boolean) {
  commands = commands
    .then(() => invoke<void>("set_input_feedback", { enabled }))
    .catch(() => {});
}
export function useKeyFeedback(
  root: RefObject<HTMLElement | null>,
  enabled: boolean,
) {
  const animator = useRef<ReturnType<typeof createKeyAnimator> | null>(null);
  useEffect(() => {
    if (!enabled) {
      if (desktop) setEnabled(false);
      return;
    }
    if (!root.current) return;
    const effect = createKeyAnimator(root.current);
    animator.current = effect;
    const motion = matchMedia("(prefers-reduced-motion: reduce)");
    let disposed = false,
      ready = !desktop;
    const allowed = () => !disposed && !document.hidden && !motion.matches;
    const sync = () => {
      if (!allowed()) effect.cancel();
      if (desktop && ready) setEnabled(allowed());
    };
    let off: (() => void) | undefined;
    if (desktop) {
      void listen<string[]>("input-feedback", ({ payload }) => {
        if (allowed()) payload.forEach((key) => effect.play(key));
      })
        .then((unlisten) => {
          if (disposed) {
            unlisten();
            return;
          }
          off = unlisten;
          ready = true;
          sync();
        })
        .catch(() => {});
    }
    const keydown = (event: KeyboardEvent) => {
      const key = keyForCode(event.code);
      if (allowed() && key) effect.play(key);
    };
    if (!desktop) window.addEventListener("keydown", keydown);
    document.addEventListener("visibilitychange", sync);
    window.addEventListener("focus", sync);
    motion.addEventListener("change", sync);
    sync();
    return () => {
      disposed = true;
      animator.current = null;
      effect.cancel();
      off?.();
      if (desktop && ready) setEnabled(false);
      window.removeEventListener("keydown", keydown);
      window.removeEventListener("focus", sync);
      document.removeEventListener("visibilitychange", sync);
      motion.removeEventListener("change", sync);
    };
  }, [root, enabled]);
  return (key: string) => {
    if (
      !document.hidden &&
      !matchMedia("(prefers-reduced-motion: reduce)").matches
    )
      animator.current?.play(key);
  };
}
