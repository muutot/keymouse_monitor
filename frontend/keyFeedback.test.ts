import { describe, it, expect, vi } from "vitest";
import { createKeyAnimator, keyForCode } from "./keyFeedback";
function fixture() {
  const animations: {
    cancel: ReturnType<typeof vi.fn>;
    onfinish: (() => void) | null;
  }[] = [];
  const element = {
    dataset: { inputKey: "a" },
    animate: vi.fn(() => {
      const animation = {
        cancel: vi.fn(),
        onfinish: null as (() => void) | null,
      };
      animations.push(animation);
      return animation;
    }),
  };
  const querySelectorAll = vi.fn(() => [element]);
  const animator = createKeyAnimator({
    querySelectorAll,
  } as unknown as HTMLElement);
  return { animator, element, animations, querySelectorAll };
}
describe("按键反馈热路径", () => {
  it("只索引一次 DOM；每次输入只操作对应键位", () => {
    const { animator, element, querySelectorAll } = fixture();
    animator.play("a");
    animator.play("a");
    animator.play("unknown");
    expect(querySelectorAll).toHaveBeenCalledTimes(1);
    expect(element.animate).toHaveBeenCalledTimes(2);
    expect(element.animate.mock.calls[0]).toBeDefined();
  });
  it("脉冲动画是叠加合成，不抹掉热区自身的居中 transform", () => {
    const { animator, element } = fixture();
    animator.play("a");
    const call = element.animate.mock.calls[0] as unknown as
      | [Keyframe[], KeyframeAnimationOptions]
      | undefined;
    // 滚轮/中键热区靠 translateX(-50%) 居中；replace 合成会在动画期间
    // 丢掉这个偏移，肉眼看就是"按钮向右跳一下"。
    expect(call?.[1].composite).toBe("add");
  });
  it("长按不会堆积动画，卸载/隐藏时取消", () => {
    const { animator, animations } = fixture();
    animator.play("a");
    animator.play("a");
    expect(animations[0].cancel).toHaveBeenCalledTimes(1);
    animator.cancel();
    expect(animations[1].cancel).toHaveBeenCalledTimes(1);
  });
  it("旧动画完成不会清掉新动画", () => {
    const { animator, animations } = fixture();
    animator.play("a");
    animator.play("a");
    animations[0].onfinish?.();
    animator.cancel();
    expect(animations[1].cancel).toHaveBeenCalledTimes(1);
  });
  it("已完成动画释放句柄", () => {
    const { animator, animations } = fixture();
    animator.play("a");
    animations[0].onfinish?.();
    animator.cancel();
    expect(animations[0].cancel).not.toHaveBeenCalled();
  });
  it("浏览器键码与采集器键名一致，包括左右修饰键、小键盘和标点", () => {
    expect(
      [
        "KeyA",
        "Digit1",
        "ShiftRight",
        "ControlLeft",
        "Numpad0",
        "NumpadAdd",
        "NumpadDecimal",
        "BracketLeft",
        "Semicolon",
        "Backslash",
        "F12",
      ].map(keyForCode),
    ).toEqual([
      "a",
      "1",
      "shift_r",
      "ctrl_l",
      "numpad0",
      "numpad_add",
      "numpad_decimal",
      "[",
      ";",
      "backslash",
      "f12",
    ]);
    expect(keyForCode("ContextMenu")).toBe("menu");
    expect(keyForCode("IntlBackslash")).toBe("intl_backslash");
    expect(keyForCode("Unidentified")).toBeUndefined();
  });
});
