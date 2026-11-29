export type DragPoint = { x: number; y: number };
export type DragPointer = DragPoint & {
  pointerId: number;
  button: number;
  buttons: number;
};
export type DragOrigin = DragPoint & { scale: number };
export type DragBackend = {
  origin: () => Promise<DragOrigin | null>;
  move: (point: DragPoint) => Promise<void>;
};

type Session = {
  pointerId: number;
  start: DragPoint;
  latest: DragPoint;
  origin: DragOrigin | null;
  moving: boolean;
  dirty: boolean;
  dragged: boolean;
};

/** No native modal move loop: delayed IPC cannot start a drag after mouseup. */
export class WindowDrag {
  private session: Session | null = null;
  constructor(
    private backend: DragBackend,
    private onError: (error: unknown) => void,
  ) {}

  async begin(pointer: DragPointer): Promise<boolean> {
    if (pointer.button !== 0 || !(pointer.buttons & 1) || this.session)
      return false;
    const session: Session = {
      pointerId: pointer.pointerId,
      start: { x: pointer.x, y: pointer.y },
      latest: { x: pointer.x, y: pointer.y },
      origin: null,
      moving: false,
      dirty: false,
      dragged: false,
    };
    this.session = session;
    try {
      const origin = await this.backend.origin();
      if (this.session !== session) return false;
      if (!origin) {
        this.end();
        return false;
      }
      session.origin = origin;
      void this.pump(session);
      return true;
    } catch (error) {
      if (this.session === session) {
        this.end();
        this.onError(error);
      }
      return false;
    }
  }

  update(pointer: DragPointer) {
    const session = this.session;
    if (!session || pointer.pointerId !== session.pointerId) return;
    // A lost mouseup must not leave the next hover in drag mode.
    if (!(pointer.buttons & 1)) {
      this.end();
      return;
    }
    session.latest = { x: pointer.x, y: pointer.y };
    if (
      !session.dragged &&
      Math.hypot(pointer.x - session.start.x, pointer.y - session.start.y) < 4
    )
      return;
    session.dragged = true;
    session.dirty = true;
    void this.pump(session);
  }

  end(pointerId?: number) {
    if (pointerId === undefined || pointerId === this.session?.pointerId)
      this.session = null;
  }

  private async pump(session: Session) {
    if (!session.origin || session.moving || this.session !== session) return;
    session.moving = true;
    try {
      while (this.session === session && session.dirty) {
        session.dirty = false;
        const { origin, latest, start } = session;
        // screenX/Y are CSS pixels; Tauri outerPosition/setPosition use physical pixels.
        await this.backend.move({
          x: Math.round(origin.x + (latest.x - start.x) * origin.scale),
          y: Math.round(origin.y + (latest.y - start.y) * origin.scale),
        });
      }
    } catch (error) {
      if (this.session === session) {
        this.end();
        this.onError(error);
      }
    } finally {
      session.moving = false;
    }
  }
}

/** Only the hit-tested background itself is draggable, never its content. */
export function isWindowDragBlank(target: Element, boundary: Element): boolean {
  return (
    boundary.contains(target) &&
    target.hasAttribute("data-window-drag-blank") &&
    !target.closest(
      "dialog, button, a, input, select, textarea, label, summary, " +
        "[contenteditable]:not([contenteditable='false']), [draggable='true'], " +
        "[role='button'], [role='link'], [role='slider'], [role='switch'], " +
        "[role='checkbox'], [data-window-drag-block]",
    )
  );
}
