import { describe, expect, it, vi } from "vitest";
import { isWindowDragBlank, WindowDrag } from "./windowDrag";
import type { DragOrigin, DragPointer } from "./windowDrag";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}
const pointer = (x = 10, y = 20, buttons = 1, pointerId = 1): DragPointer => ({
  x,
  y,
  buttons,
  pointerId,
  button: 0,
});
const origin = { x: 100, y: 200, scale: 1.5 };
const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 0));
function setup(read = async (): Promise<DragOrigin | null> => origin) {
  const move = vi.fn(async (_point: { x: number; y: number }) => {});
  const error = vi.fn();
  return { drag: new WindowDrag({ origin: read, move }, error), move, error };
}

describe("窗口拖拽生命周期", () => {
  it("只点一下不会进入拖拽或移动窗口", async () => {
    const { drag, move } = setup();
    await drag.begin(pointer());
    drag.update(pointer(12, 21));
    drag.end(1);
    drag.update(pointer(90, 90, 0));
    expect(move).not.toHaveBeenCalled();
  });
  it("鼠标已松开时，迟到的 IPC 不得开始拖拽", async () => {
    const read = deferred<DragOrigin | null>();
    const { drag, move } = setup(() => read.promise);
    const begin = drag.begin(pointer());
    drag.update(pointer(30, 40));
    drag.end(1);
    read.resolve(origin);
    expect(await begin).toBe(false);
    expect(move).not.toHaveBeenCalled();
  });
  it("按 DPI 换算位置，松开之后不再跟随鼠标", async () => {
    const { drag, move } = setup();
    await drag.begin(pointer());
    drag.update(pointer(30, 40));
    await tick();
    expect(move).toHaveBeenLastCalledWith({ x: 130, y: 230 });
    drag.end(1);
    drag.update(pointer(80, 90));
    expect(move).toHaveBeenCalledTimes(1);
  });
  it("丢失 mouseup 后收到 buttons=0 会自动结束", async () => {
    const { drag, move } = setup();
    await drag.begin(pointer());
    drag.update(pointer(80, 90, 0));
    drag.update(pointer(90, 100));
    expect(move).not.toHaveBeenCalled();
  });
  it("取消、失焦或失去捕获后允许重新拖动", async () => {
    const { drag, move } = setup();
    await drag.begin(pointer());
    drag.end();
    expect(await drag.begin(pointer(40, 50))).toBe(true);
    drag.update(pointer(50, 60));
    await tick();
    expect(move).toHaveBeenCalledTimes(1);
  });
  it("迟到的旧会话不能影响下一次拖动", async () => {
    const read = deferred<DragOrigin | null>();
    let count = 0;
    const { drag, move } = setup(() =>
      ++count === 1 ? read.promise : Promise.resolve(origin),
    );
    const old = drag.begin(pointer());
    drag.end();
    await drag.begin(pointer(30, 40));
    read.resolve(origin);
    expect(await old).toBe(false);
    drag.update(pointer(50, 60));
    await tick();
    expect(move).toHaveBeenCalledWith({ x: 130, y: 230 });
  });
  it("移动 IPC 只保留最新位置，结束时丢弃待处理位置", async () => {
    const pending = deferred<void>();
    const move = vi.fn(() => pending.promise);
    const drag = new WindowDrag({ origin: async () => origin, move }, vi.fn());
    await drag.begin(pointer());
    drag.update(pointer(30, 40));
    drag.update(pointer(50, 60));
    drag.update(pointer(70, 80));
    expect(move).toHaveBeenCalledTimes(1);
    drag.end();
    pending.resolve();
    await tick();
    expect(move).toHaveBeenCalledTimes(1);
  });
  it("移动失败后结束会话，不阻断后续操作", async () => {
    const move = vi
      .fn()
      .mockRejectedValueOnce(Error("IPC failed"))
      .mockResolvedValue(undefined);
    const error = vi.fn();
    const drag = new WindowDrag({ origin: async () => origin, move }, error);
    await drag.begin(pointer());
    drag.update(pointer(30, 40));
    await tick();
    expect(error).toHaveBeenCalledTimes(1);
    expect(await drag.begin(pointer())).toBe(true);
  });
  it("不响应右键、其他指针，也不移动最大化窗口", async () => {
    const { drag, move } = setup(async () => null);
    expect(await drag.begin({ ...pointer(), button: 2 })).toBe(false);
    expect(await drag.begin(pointer())).toBe(false);
    drag.update(pointer(30, 40, 1, 2));
    expect(move).not.toHaveBeenCalled();
  });
  it("已开始拖动后可以回到原点", async () => {
    const { drag, move } = setup();
    await drag.begin(pointer());
    drag.update(pointer(30, 40));
    await tick();
    drag.update(pointer());
    await tick();
    expect(move).toHaveBeenLastCalledWith({ x: 100, y: 200 });
  });
});

function blankTarget(blank = true, blockedBy: string | null = null) {
  const target = {
    hasAttribute: vi.fn(
      (name: string) => name === "data-window-drag-blank" && blank,
    ),
    closest: vi.fn((selector: string) =>
      blockedBy && selector.includes(blockedBy) ? {} : null,
    ),
  } as unknown as Element;
  const boundary = { contains: vi.fn(() => true) } as unknown as Element;
  return { target, boundary };
}

describe("窗口空白拖动区域", () => {
  it("只接受标记容器本身的留白，不继承父容器的可拖动状态", () => {
    const blank = blankTarget();
    expect(isWindowDragBlank(blank.target, blank.boundary)).toBe(true);
    const content = blankTarget(false);
    expect(isWindowDragBlank(content.target, content.boundary)).toBe(false);
    expect(content.target.closest).not.toHaveBeenCalled();
  });
  it.each([
    "button",
    "a",
    "input",
    "select",
    "textarea",
    "label",
    "summary",
    "dialog",
    "[contenteditable]:not([contenteditable='false'])",
    "[draggable='true']",
    "[role='button']",
    "[role='link']",
    "[role='slider']",
    "[role='switch']",
    "[role='checkbox']",
    "[data-window-drag-block]",
  ])("不从 %s 及其内部留白开始拖动", (blockedBy) => {
    const { target, boundary } = blankTarget(true, blockedBy);
    expect(isWindowDragBlank(target, boundary)).toBe(false);
  });
  it("忽略窗口容器以外的事件（例如 portal）", () => {
    const { target, boundary } = blankTarget();
    vi.mocked(boundary.contains).mockReturnValue(false);
    expect(isWindowDragBlank(target, boundary)).toBe(false);
    expect(target.hasAttribute).not.toHaveBeenCalled();
  });
});
