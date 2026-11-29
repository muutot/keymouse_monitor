import { useEffect, useRef } from "react";
import type { PointerEvent as ReactPointerEvent, ReactNode } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow, PhysicalPosition } from "@tauri-apps/api/window";
import { isWindowDragBlank, WindowDrag } from "./windowDrag";

export default function WindowDragRegion({
  className,
  children,
}: {
  className: string;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const drag = useRef<WindowDrag | null>(null);
  const generation = useRef(0);
  useEffect(() => {
    if (!isTauri()) return;
    const windowHandle = getCurrentWindow();
    const controller = new WindowDrag(
      {
        origin: async () => {
          if (await windowHandle.isMaximized()) return null;
          const [position, scale] = await Promise.all([
            windowHandle.outerPosition(),
            windowHandle.scaleFactor(),
          ]);
          return { x: position.x, y: position.y, scale };
        },
        move: (point) =>
          windowHandle.setPosition(new PhysicalPosition(point.x, point.y)),
      },
      (error) => {
        release();
        console.warn("无法拖动窗口：", error);
      },
    );
    drag.current = controller;
    const release = () => {
      generation.current++;
      const element = ref.current;
      const pointerId = element?.dataset.dragPointer;
      if (element && pointerId !== undefined) {
        delete element.dataset.dragPointer;
        if (element.hasPointerCapture(Number(pointerId)))
          element.releasePointerCapture(Number(pointerId));
      }
    };
    const stop = () => {
      controller.end();
      release();
    };
    const finish = (event: PointerEvent) => {
      if (ref.current?.dataset.dragPointer !== String(event.pointerId)) return;
      stop();
    };
    const move = (event: PointerEvent) => {
      controller.update({
        x: event.screenX,
        y: event.screenY,
        pointerId: event.pointerId,
        button: event.button,
        buttons: event.buttons,
      });
      if (
        !(event.buttons & 1) &&
        ref.current?.dataset.dragPointer === String(event.pointerId)
      )
        release();
    };
    const visibility = () => {
      if (document.hidden) stop();
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", finish);
    window.addEventListener("pointercancel", finish);
    window.addEventListener("blur", stop);
    document.addEventListener("visibilitychange", visibility);
    return () => {
      stop();
      drag.current = null;
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", finish);
      window.removeEventListener("pointercancel", finish);
      window.removeEventListener("blur", stop);
      document.removeEventListener("visibilitychange", visibility);
    };
  }, []);
  const start = (event: ReactPointerEvent<HTMLDivElement>) => {
    const controller = drag.current;
    if (
      !controller ||
      event.defaultPrevented ||
      event.button !== 0 ||
      !(event.buttons & 1) ||
      !(event.target instanceof Element) ||
      !isWindowDragBlank(event.target, event.currentTarget)
    )
      return;
    event.preventDefault();
    const element = event.currentTarget;
    if (element.dataset.dragPointer !== undefined) return;
    const attempt = ++generation.current;
    element.setPointerCapture(event.pointerId);
    element.dataset.dragPointer = String(event.pointerId);
    void controller
      .begin({
        x: event.screenX,
        y: event.screenY,
        pointerId: event.pointerId,
        button: event.button,
        buttons: event.buttons,
      })
      .then((started) => {
        if (
          !started &&
          generation.current === attempt &&
          element.dataset.dragPointer === String(event.pointerId)
        ) {
          delete element.dataset.dragPointer;
          if (element.hasPointerCapture(event.pointerId))
            element.releasePointerCapture(event.pointerId);
        }
      });
  };
  return (
    <div
      ref={ref}
      className={className}
      data-window-drag-blank
      onPointerDown={start}
      onLostPointerCapture={(event) => {
        if (event.currentTarget.dataset.dragPointer !== String(event.pointerId))
          return;
        drag.current?.end(event.pointerId);
        delete event.currentTarget.dataset.dragPointer;
      }}
    >
      {children}
    </div>
  );
}
