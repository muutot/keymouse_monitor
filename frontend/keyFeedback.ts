/** One finite compositor animation per key; no React updates or frame loop. */
export function createKeyAnimator(root: Pick<HTMLElement, "querySelectorAll">) {
  const elements = new Map<string, HTMLElement[]>();
  root.querySelectorAll<HTMLElement>("[data-input-key]").forEach((element) => {
    const key = element.dataset.inputKey;
    if (!key) return;
    const list = elements.get(key) ?? [];
    list.push(element);
    elements.set(key, list);
  });
  const active = new Map<HTMLElement, Animation>();
  return {
    play(key: string) {
      for (const element of elements.get(key) ?? []) {
        active.get(element)?.cancel();
        const animation = element.animate(
          [
            {
              transform: "translateY(2px) scale(.96)",
              boxShadow:
                "inset 0 0 0 2px rgba(125,211,252,.9), 0 0 14px rgba(125,211,252,.45)",
            },
            {
              transform: "translateY(0) scale(1)",
              boxShadow:
                "inset 0 0 0 2px rgba(125,211,252,0), 0 0 14px rgba(125,211,252,0)",
            },
          ],
          {
            duration: 240,
            easing: "cubic-bezier(.2,.7,.3,1)",
            // Additive: several hot zones center themselves with a CSS
            // transform (mouse wheel/middle use translateX(-50%)); a
            // replacing animation would drop that offset and visibly shift
            // the zone sideways for the duration of the pulse.
            composite: "add",
          },
        );
        active.set(element, animation);
        animation.onfinish = () => {
          if (active.get(element) === animation) active.delete(element);
        };
      }
    },
    cancel() {
      active.forEach((animation) => animation.cancel());
      active.clear();
    },
  };
}

export function keyForCode(code: string): string | undefined {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3).toLowerCase();
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (/^F([1-9]|1[0-2])$/.test(code)) return code.toLowerCase();
  if (/^Numpad[0-9]$/.test(code)) return "numpad" + code.slice(6);
  return (
    {
      Escape: "esc",
      Space: "space",
      Enter: "enter",
      Tab: "tab",
      Backspace: "backspace",
      CapsLock: "caps_lock",
      ShiftLeft: "shift_l",
      ShiftRight: "shift_r",
      ControlLeft: "ctrl_l",
      ControlRight: "ctrl_r",
      AltLeft: "alt_l",
      AltRight: "alt_r",
      MetaLeft: "meta",
      MetaRight: "meta_r",
      ContextMenu: "menu",
      ArrowUp: "up",
      ArrowDown: "down",
      ArrowLeft: "left",
      ArrowRight: "right",
      Delete: "delete",
      Insert: "insert",
      Home: "home",
      End: "end",
      PageUp: "page_up",
      PageDown: "page_down",
      Minus: "-",
      Equal: "=",
      BracketLeft: "[",
      BracketRight: "]",
      Backslash: "backslash",
      IntlBackslash: "intl_backslash",
      Semicolon: ";",
      Quote: "'",
      Backquote: "`",
      Comma: ",",
      Period: ".",
      Slash: "/",
      NumLock: "numpad_lock",
      NumpadEnter: "numpad_enter",
      NumpadAdd: "numpad_add",
      NumpadSubtract: "numpad_subtract",
      NumpadMultiply: "numpad_multiply",
      NumpadDivide: "numpad_divide",
      NumpadDecimal: "numpad_decimal",
      PrintScreen: "print_screen",
      ScrollLock: "scroll_lock",
      Pause: "pause",
    } as Record<string, string>
  )[code];
}
