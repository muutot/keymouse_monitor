import type { TodoItem } from "./types";
import { Panel, Note } from "./components";
import {
  buildTodoTree,
  childProgress,
  dueState,
  formatDueLabel,
  todoStats,
} from "./todos";

/**
 * The to-do tab's landing view: what is due or overdue, then what is coming up.
 * Input statistics deliberately stay out of here — the same numbers are the
 * whole point of the 总览 page, and duplicating them pushed the actual todos
 * below the fold.
 */
export default function TodoWorkbench({
  items,
  onOpen,
}: {
  items: TodoItem[];
  onOpen: (item: TodoItem) => void;
}) {
  const stats = todoStats(items);
  const tree = buildTodoTree(items);

  const today = new Date();
  const todayKey = [
    today.getFullYear(),
    String(today.getMonth() + 1).padStart(2, "0"),
    String(today.getDate()).padStart(2, "0"),
  ].join("-");

  const dueToday = tree.filter(
    ({ parent }) =>
      !parent.done && parent.due_date && parent.due_date <= todayKey,
  );
  const upcoming = tree
    .filter(
      ({ parent }) => !parent.done && parent.due_date && parent.due_date > todayKey,
    )
    .slice(0, 5);

  const row = ({ parent, children }: (typeof tree)[number]) => {
    const state = dueState(parent);
    const ratio = childProgress(children);
    return (
      <li key={parent.id} className="todo-row">
        <div className="todo-body" role="button" tabIndex={0}
          onClick={() => onOpen(parent)}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              onOpen(parent);
            }
          }}
        >
          <b>{parent.title}</b>
          <small>
            {parent.due_date && (
              <span className={"todo-due " + state}>{formatDueLabel(parent)}</span>
            )}
            {children.length > 0 && (
              <span className="todo-child-count">
                {children.filter((c) => c.done).length}/{children.length} 子项
              </span>
            )}
            {parent.tags.map((tag) => (
              <span key={tag} className="todo-tag">
                {tag}
              </span>
            ))}
          </small>
        </div>
        {children.length > 0 && (
        <span className="todo-mini-bar" aria-hidden="true">
          <i style={{ width: `${ratio * 100}%` }} />
        </span>
        )}
        {parent.priority > 0 && (
          <span
            className={"todo-priority-dot p" + parent.priority}
            aria-label={`优先级 ${parent.priority}`}
          />
        )}
      </li>
    );
  };

  return (
    <>
      <div className="todo-overview session-overview">
        <div>
          <span>待完成</span>
          <strong>
            {stats.active}
            <small>条</small>
          </strong>
        </div>
        <div>
          <span>今天到期</span>
          <strong>
            {stats.dueToday}
            <small>条</small>
          </strong>
        </div>
        <div>
          <span>已过期</span>
          <strong>
            {stats.overdue}
            <small>条</small>
          </strong>
        </div>
        <div>
          <span>今天完成</span>
          <strong>
            {stats.doneToday}
            <small>条</small>
          </strong>
        </div>
      </div>

      <div className="todo-due-grid">
        <Panel
          title="今天与逾期"
          eyebrow="DUE & OVERDUE"
          action={<span className="panel-tag">{dueToday.length} 条</span>}
        >
          {dueToday.length === 0 ? (
            <p className="todo-hint">今天没有到期或逾期条目。</p>
          ) : (
            <ul className="todo-list">{dueToday.map(row)}</ul>
          )}
          <Note>
            截止日期算到当天结束；填了截止时间的条目过了那一刻即算逾期。
          </Note>
        </Panel>
      </div>

      <Panel
        title="接下来"
        eyebrow="UP NEXT"
        action={<span className="panel-tag">{upcoming.length} 条</span>}
      >
        {upcoming.length === 0 ? (
          <p className="todo-hint">没有设置未来截止日期的待办。</p>
        ) : (
          <ul className="todo-list">{upcoming.map(row)}</ul>
        )}
      </Panel>
    </>
  );
}
