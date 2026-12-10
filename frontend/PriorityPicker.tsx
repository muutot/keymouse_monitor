import { PRIORITIES } from "./todos";

/**
 * Priority picker with native radio semantics: exactly one option is checked,
 * and the browser owns that state. Each choice is its own labeled card, so a
 * hover on one can never light up another — the old segmented-button design
 * shared backgrounds and borders, which read as several options being active.
 */
export function PriorityPicker({
  value,
  onChange,
}: {
  value: number;
  onChange: (value: number) => void;
}) {
  return (
    <fieldset className="priority-picker" aria-label="优先级">
      {PRIORITIES.map((p) => (
        <label key={p.value} className={"priority-choice priority-" + p.tone}>
          <input
            type="radio"
            name="todo-priority"
            value={p.value}
            checked={value === p.value}
            onChange={() => onChange(p.value)}
          />
          <span>{p.label}</span>
        </label>
      ))}
    </fieldset>
  );
}
