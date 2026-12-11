import { useEffect, useMemo, useRef, useState } from "react";
import {
  CalendarCheck,
  CalendarX2,
  ArrowDown,
  ArrowUp,
  Check,
  CheckCheck,
  ChevronLeft,
  ChevronRight,
  GripVertical,
  Pencil,
  Plus,
  Trash2,
  X,
} from "lucide-react";
import { DateField } from "./DateField";
import { DateTimeFields } from "./DateTimeFields";
import { DropdownSelect } from "./components";
import { PriorityPicker } from "./PriorityPicker";
import * as service from "./service";
import type { TodoItem, TodoPatch } from "./types";
import {
  TODO_NOTES_MAX,
  TODO_PROGRESS_MAX,
  TODO_TAGS_MAX,
  TODO_TITLE_MAX,
  childProgress,
  compareTodoBySavedOrder,
  formatTodoTime,
  leadToSeconds,
  leadUnitFor,
  type LeadUnit,
  todayKeyOf,
  parseTags,
  validateDueDate,
  validateDueTime,
  validateTags,
  validateTodoNotes,
  validateTodoProgress,
  validateTodoTitle,
} from "./todos";

/**
 * Full editor for one todo. Every field is edited in a local draft and written
 * with a single sparse patch on save, so a cancelled edit leaves the stored
 * item untouched — the row list stays authoritative while the dialog is open.
 */
export default function TodoDetail({
  item,
  parent,
  children,
  onClose,
  onChanged,
  onOpenParent,
  onDelete,
  onNavigate,
  canNavigatePrev,
  canNavigateNext,
  initialTab = "detail",
  onOpenChild,
}: {
  item: TodoItem;
  /** The parent when this item is a sub-task; null for a top-level todo. */
  parent: TodoItem | null;
  children: TodoItem[];
  onClose: () => void;
  /** Jump to the parent's own detail view. */
  onOpenParent: (parent: TodoItem) => void;
  /** Open a sub-task's own detail panel. */
  onOpenChild: (child: TodoItem) => void;
  /** Shared delete guard; asks for confirmation when children exist. */
  onDelete: (item: TodoItem) => void;
  /** Move to the previous/next task in the current list. */
  onNavigate: (delta: number) => void;
  canNavigatePrev: boolean;
  canNavigateNext: boolean;
  /** Where to land when opened from a row shortcut (e.g. "N 条进展"). */
  initialTab?: "detail" | "subs" | "progress";
  onChanged: () => Promise<void>;
}) {
  const [draft, setDraft] = useState({
    title: item.title,
    notes: item.notes,
    due_date: item.due_date ?? "",
    due_time: item.due_time ?? "",
    repeat_rule: item.repeat_rule ?? "",
    duration_minutes: item.duration_minutes?.toString() ?? "",
    lead: (() => { const p = leadUnitFor(item.reminder_lead_seconds ?? 0); return item.reminder_lead_seconds ? p.value : ""; })(),
    lead_unit: leadUnitFor(item.reminder_lead_seconds ?? 0).unit as LeadUnit,
    priority: item.priority,
    tags: item.tags.join(", "),
  });
  const [progressDraft, setProgressDraft] = useState("");
  const [subDraft, setSubDraft] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  // The panel used to be one long column: fields, actions, sub-items, progress.
  // Splitting it into tabs keeps the editable fields reachable without scrolling
  // past two lists, which is the shape the rest of the app uses for dense pages.
  const [tab, setTab] = useState<"detail" | "subs" | "progress">(initialTab);
  const [dateResetKey, setDateResetKey] = useState(0);
  const [editingProgressIndex, setEditingProgressIndex] = useState<number | null>(null);
  const [progressEditDraft, setProgressEditDraft] = useState("");
  const [editingChildId, setEditingChildId] = useState<string | null>(null);
  const [childEditDraft, setChildEditDraft] = useState("");
  // The drag ref is authoritative for in-flight events; React state only drives
  // rendering. dragover is continuous-priority, so it can fire several times
  // before the state update commits.
  const [dragOrder, setDragOrder] = useState<string[] | null>(null);
  const [dropTargetId, setDropTargetId] = useState<string | null>(null);
  const draggingId = useRef<string | null>(null);
  const dragOrderRef = useRef<string[] | null>(null);
  const dropCommitted = useRef(false);
  const notesRef = useRef<HTMLTextAreaElement>(null);

  // Keyboard shortcuts while the detail panel is open: Esc closes, Up/Down
  // step through tasks. Skip when the focus is in a text field so typing is
  // never hijacked. The handler is bound to the window because the panel is
  // not focused automatically on open.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement | null;
      const typing = el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.isContentEditable);
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
        return;
      }
      if (typing) return;
      if (e.key === "ArrowUp" && canNavigatePrev) {
        e.preventDefault();
        onNavigate(-1);
      } else if (e.key === "ArrowDown" && canNavigateNext) {
        e.preventDefault();
        onNavigate(1);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, onNavigate, canNavigatePrev, canNavigateNext]);

  // A patch carries only what actually changed: sending every field would also
  // rewrite down_at / created_at semantics on the Rust side for no reason.
  const patch = useMemo<TodoPatch>(() => {
    const next: TodoPatch = {};
    if (draft.title !== item.title) next.title = draft.title;
    if (draft.notes !== item.notes) next.notes = draft.notes;
    const due = draft.due_date || null;
    if (due !== item.due_date) next.due_date = due;
    const time = due ? draft.due_time || null : null;
    if (time !== item.due_time) next.due_time = time;
    const repeat = draft.repeat_rule || null;
    if (repeat !== item.repeat_rule) next.repeat_rule = repeat;
    const duration = draft.duration_minutes ? Number(draft.duration_minutes) : null;
    if (duration !== item.duration_minutes) next.duration_minutes = duration;
    const lead = draft.lead ? leadToSeconds(draft.lead, draft.lead_unit) ?? 0 : null;
    if (lead !== item.reminder_lead_seconds) next.reminder_lead_seconds = lead;
    if (draft.priority !== item.priority) next.priority = draft.priority;
    const tags = parseTags(draft.tags);
    if (tags.join("\u0000") !== item.tags.join("\u0000")) next.tags = tags;
    return next;
  }, [draft, item]);

  const run = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError("");
    try {
      await fn();
      await onChanged();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const validateDraft = (): string | null => {
    const next = patch;
    if ("title" in next) {
      const bad = validateTodoTitle(next.title ?? "");
      if (bad) return bad;
    }
    if ("notes" in next) {
      const bad = validateTodoNotes(next.notes ?? "");
      if (bad) return bad;
    }
    const due = validateDueDate(draft.due_date);
    if (due) return due;
    const time = validateDueTime(due === null ? draft.due_time : "");
    if (time) return time;
    if (draft.repeat_rule && !["daily", "weekly", "monthly"].includes(draft.repeat_rule)) {
      return "重复规则只能是每天/每周/每月";
    }
    if (draft.duration_minutes && (!Number.isFinite(Number(draft.duration_minutes)) || Number(draft.duration_minutes) < 0 || Number(draft.duration_minutes) > 1440)) {
      return "时长需在 0 到 1440 分钟之间";
    }
    if (draft.lead && (!Number.isFinite(Number(draft.lead)) || Number(draft.lead) < 0 || (leadToSeconds(draft.lead, draft.lead_unit) ?? 0) > 86400)) {
      return "提前提醒不能超过 1 天";
    }
    if (draft.due_time && !draft.due_date) return "截止时间必须配合截止日期";
    if ("tags" in next) {
      const bad = validateTags(next.tags ?? []);
      if (bad) return bad;
    }
    return null;
  };

  const save = async () => {
    const bad = validateDraft();
    if (bad) {
      setError(bad);
      return;
    }
    if (Object.keys(patch).length === 0) {
      onClose();
      return;
    }
    await run(async () => {
      await service.updateTodo(item.id, patch);
      onClose();
    });
  };

  const addProgress = () => {
    const bad = validateTodoProgress(progressDraft);
    if (bad) {
      setError(bad);
      return;
    }
    const text = progressDraft.trim();
    setProgressDraft("");
    void run(() => service.addTodoProgress(item.id, text));
  };

  const addSub = () => {
    const bad = validateTodoTitle(subDraft);
    if (bad) {
      setError(bad);
      return;
    }
    const title = subDraft.trim();
    setSubDraft("");
    void run(() => service.createTodo({ title, parent_id: item.id }));
  };

  const saveProgressEdit = (index: number) => {
    const invalid = validateTodoProgress(progressEditDraft);
    if (invalid) {
      setError(invalid);
      return;
    }
    const text = progressEditDraft.trim();
    setEditingProgressIndex(null);
    if (text === item.progress[index].text) return;
    void run(() => service.updateTodoProgress(item.id, index, text));
  };

  const saveChildEdit = (child: TodoItem) => {
    const invalid = validateTodoTitle(childEditDraft);
    if (invalid) {
      setError(invalid);
      return;
    }
    const title = childEditDraft.trim();
    setEditingChildId(null);
    if (title === child.title) return;
    void run(() => service.updateTodo(child.id, { title }));
  };

  const orderedChildren = useMemo(() => {
    const ordered = [...children].sort(compareTodoBySavedOrder);
    if (!dragOrder) return ordered;
    const rank = new Map(dragOrder.map((id, index) => [id, index]));
    return ordered.sort((a, b) => (rank.get(a.id) ?? 0) - (rank.get(b.id) ?? 0));
  }, [children, dragOrder]);

  const moveChild = (index: number, delta: number) => {
    const next = [...orderedChildren];
    const target = index + delta;
    if (target < 0 || target >= next.length) return;
    [next[index], next[target]] = [next[target], next[index]];
    void run(() => service.reorderTodoChildren(item.id, next.map((child) => child.id)));
  };

  const finishDrag = (committed: boolean) => {
    const dragged = draggingId.current;
    draggingId.current = null;
    const next = dragOrderRef.current;
    dragOrderRef.current = null;
    setDropTargetId(null);
    setDragOrder(null);
    if (!dragged || !next || next.length !== children.length) return;
    if (!committed) return;
    const before = [...children].sort(compareTodoBySavedOrder).map((child) => child.id);
    if (next.every((id, index) => id === before[index])) return;
    void run(() => service.reorderTodoChildren(item.id, next));
  };

  const doneChildren = orderedChildren.filter((child) => child.done).length;

  return (
    <div className="todo-detail">
      <div className="todo-detail-head">
        <div className="todo-detail-title-wrap">
          <div>
            <span className="eyebrow">TASK DETAIL</span>
            <h2>{item.done ? "已完成待办" : "待办详情"}</h2>
          </div>
          {parent && (
            <button
              type="button"
              className="todo-parent-link"
              onClick={() => onOpenParent(parent)}
              title={`打开父待办：${parent.title}`}
            >
              属于
              <b>{parent.title}</b>
              <ChevronRight size={12} aria-hidden="true" />
            </button>
          )}
        </div>
        <div className="todo-detail-nav">
          <button
            type="button"
            className="icon-button"
            aria-label="上一个待办"
            title="上一个待办"
            disabled={!canNavigatePrev}
            onClick={() => onNavigate(-1)}
          >
            <ChevronLeft size={14} />
          </button>
          <button
            type="button"
            className="icon-button"
            aria-label="下一个待办"
            title="下一个待办"
            disabled={!canNavigateNext}
            onClick={() => onNavigate(1)}
          >
            <ChevronRight size={14} />
          </button>
          <button
            type="button"
            className="icon-button"
            aria-label="关闭详情"
            onClick={onClose}
          >
            <X size={15} />
          </button>
        </div>
      </div>

      {error && (
        <div className="error-banner" role="alert">
          <span>{error}</span>
          <button type="button" onClick={() => setError("")}>
            知道了
          </button>
        </div>
      )}

      <div className="settings-tabs todo-detail-tabs" role="tablist" aria-label="详情分组">
        <button
          type="button"
          role="tab"
          aria-selected={tab === "detail"}
          className={tab === "detail" ? "selected" : ""}
          onClick={() => setTab("detail")}
        >
          详情
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "subs"}
          className={tab === "subs" ? "selected" : ""}
          onClick={() => setTab("subs")}
        >
          子项
          <span className="todo-tab-count">{children.length}</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "progress"}
          className={tab === "progress" ? "selected" : ""}
          onClick={() => setTab("progress")}
        >
          进展
          <span className="todo-tab-count">{item.progress.length}</span>
        </button>
      </div>

      {tab === "detail" && (
        <>
        <label className="todo-field">
          <span>标题</span>
          <input
            value={draft.title}
            aria-label="待办标题"
            onChange={(e) => setDraft({ ...draft, title: e.target.value })}
          />
        </label>

        <div className="todo-field-row">
          <label className="todo-field todo-due-field">
            <span>截止日期与时间</span>
            <div className="todo-dt-field">
              <DateTimeFields
                date={draft.due_date}
                time={draft.due_time}
                disabledTime={!draft.due_date}
                onChange={(date, time) => setDraft((d) => ({ ...d, due_date: date, due_time: time }))}
              />
              <span className="todo-due-actions">
                <button
                  type="button"
                  aria-label="填充今日"
                  title="填充今日"
                  onClick={() => setDraft((d) => ({ ...d, due_date: todayKeyOf(new Date()), due_time: d.due_time || "23:59" }))}
                >
                  <CalendarCheck size={14} />
                </button>
                <button
                  type="button"
                  aria-label="清空截止日期"
                  title="清空截止日期"
                  onClick={() => setDraft((d) => ({ ...d, due_date: "", due_time: "" }))}
                >
                  <CalendarX2 size={14} />
                </button>
              </span>
            </div>
          </label>
        </div>

        <div className="todo-field-row">
          <label className="todo-field">
            <span>重复</span>
            <DropdownSelect
              ariaLabel="重复规则"
              value={draft.repeat_rule}
              options={[
                { value: "", label: "不重复" },
                { value: "daily", label: "每天" },
                { value: "weekly", label: "每周" },
                { value: "monthly", label: "每月" },
              ]}
              onChange={(next: string) => setDraft({ ...draft, repeat_rule: next })}
            />
          </label>
          <label className="todo-field">
            <span>优先级</span>
            <PriorityPicker
              value={draft.priority}
              onChange={(priority) => setDraft({ ...draft, priority })}
            />
          </label>
        </div>

        <div className="todo-field-row">
          <label className="todo-field">
            <span>时长（分钟）</span>
            <input
              aria-label="时长"
              inputMode="numeric"
              placeholder="例如 90"
              value={draft.duration_minutes}
              onChange={(e) => setDraft({ ...draft, duration_minutes: e.target.value })}
            />
          </label>
          <label className="todo-field">
            <span>提前提醒（留空用全局）</span>
            <div className="todo-lead-field">
              <input
                aria-label="提前提醒"
                inputMode="numeric"
                placeholder="例如 30"
                value={draft.lead}
                onChange={(e) => setDraft({ ...draft, lead: e.target.value })}
              />
              <DropdownSelect
                ariaLabel="提前提醒单位"
                value={draft.lead_unit}
                options={[
                  { value: "second", label: "秒" },
                  { value: "minute", label: "分钟" },
                  { value: "hour", label: "小时" },
                  { value: "day", label: "天" },
                ]}
                onChange={(next: string) => setDraft({ ...draft, lead_unit: next as LeadUnit })}
              />
            </div>
          </label>
        </div>

        <div className="todo-field-row todo-field-row-full">
          <label className="todo-field">
            <span>标签（逗号分隔，最多 {TODO_TAGS_MAX} 个）</span>
            <input
              aria-label="标签"
              placeholder="工作, 本周"
              value={draft.tags}
              onChange={(e) => setDraft({ ...draft, tags: e.target.value })}
            />
          </label>
        </div>

        <label className="todo-field">
          <span>备注</span>
          <textarea
            ref={notesRef}
            aria-label="备注"
            rows={3}
            maxLength={TODO_NOTES_MAX}
            placeholder="补充说明、链接、验收标准…"
            value={draft.notes}
            onChange={(e) => setDraft({ ...draft, notes: e.target.value })}
          />
        </label>

        <div className="todo-detail-actions">
          <button
            type="button"
            className="primary-button"
            disabled={busy}
            onClick={() => void save()}
          >
            保存修改
          </button>
          <button
            type="button"
            className="secondary-button"
            disabled={busy}
            onClick={() =>
              void run(() => service.setTodoDone(item.id, !item.done))
            }
          >
            <Check size={14} />
            {item.done ? "标记为未完成" : "标记为完成"}
          </button>
          <button
            type="button"
            className="danger-button"
            disabled={busy}
            onClick={() => onDelete(item)}
          >
            <Trash2 size={14} />
            删除
          </button>
        </div>
      <div className="todo-detail-meta">
        <span>建于 {formatTodoTime(item.created_at) || "—"}</span>
        {item.done_at && <span>完成于 {formatTodoTime(item.done_at)}</span>}
      </div>
        </>
      )}


      {tab === "subs" ? (
        <section className="todo-subsection">
          {/* The tab already names the section, so this row carries only the
              status line instead of repeating "子项" as a bold heading. */}
          <div className="todo-tab-meta">
            {orderedChildren.length > 0
              ? `${doneChildren}/${orderedChildren.length} 完成 · ${Math.round(childProgress(orderedChildren) * 100)}%`
              : "拆成可勾选的小步"}
          </div>
          {orderedChildren.length > 0 && (
            <div className="todo-subbar" aria-hidden="true">
              <i style={{ width: `${childProgress(orderedChildren) * 100}%` }} />
            </div>
          )}
          <ul className="todo-list">
            {orderedChildren.map((child, index) => (
              <li
                key={child.id}
                className={
                  "todo-row" +
                  (child.done ? " done" : "") +
                  (dropTargetId === child.id ? " drop-target" : "")
                }
                onDragOver={(e) => {
                  const dragged = draggingId.current;
                  const current = dragOrderRef.current;
                  if (!dragged || !current || dragged === child.id) return;
                  e.preventDefault();
                  e.dataTransfer.dropEffect = "move";
                  setDropTargetId(child.id);
                  const next = current.filter((id) => id !== dragged);
                  const target = next.indexOf(child.id);
                  if (target < 0) return;
                  next.splice(target, 0, dragged);
                  if (next.some((id, i) => id !== current[i])) {
                    dragOrderRef.current = next;
                    setDragOrder(next);
                  }
                }}
                onDrop={(e) => {
                  e.preventDefault();
                  dropCommitted.current = true;
                  finishDrag(true);
                }}
              >
                <button
                  type="button"
                  className="todo-drag-handle"
                  aria-label="拖动子项排序"
                  title="按住拖动排序"
                  disabled={busy || orderedChildren.length < 2}
                  draggable={!busy && orderedChildren.length > 1}
                  onDragStart={(e) => {
                    draggingId.current = child.id;
                    dropCommitted.current = false;
                    const ids = orderedChildren.map((item) => item.id);
                    dragOrderRef.current = ids;
                    setDragOrder(ids);
                    e.dataTransfer.effectAllowed = "move";
                    e.dataTransfer.setData("text/plain", child.id);
                  }}
                  onDragEnd={() => finishDrag(dropCommitted.current)}
                >
                  <GripVertical size={13} aria-hidden="true" />
                </button>
                <button
                  type="button"
                  className="todo-check"
                  aria-pressed={child.done}
                  aria-label={child.done ? "标记为未完成" : "标记为已完成"}
                  disabled={busy}
                  onClick={() =>
                    void run(() => service.setTodoDone(child.id, !child.done))
                  }
                >
                  {child.done && <Check size={12} />}
                </button>
                {editingChildId === child.id ? (
                  <form
                    className="todo-edit"
                    onSubmit={(e) => {
                      e.preventDefault();
                      saveChildEdit(child);
                    }}
                  >
                    <input
                      autoFocus
                      aria-label="编辑子项标题"
                      maxLength={TODO_TITLE_MAX}
                      value={childEditDraft}
                      onChange={(e) => setChildEditDraft(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Escape") setEditingChildId(null);
                      }}
                    />
                    <button type="submit" aria-label="保存子项标题" disabled={busy}>
                      <Check size={13} />
                    </button>
                  </form>
                ) : (
                  <div
                    className="todo-body"
                    role="button"
                    tabIndex={0}
                    title="打开子项详情"
                    onClick={() => onOpenChild(child)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        onOpenChild(child);
                      }
                    }}
                  >
                    <b>{child.title}</b>
                  </div>
                )}
                <div className="todo-actions">
                  <button
                    type="button"
                    aria-label="上移子项"
                    title="上移"
                    disabled={busy || index === 0}
                    onClick={() => moveChild(index, -1)}
                  >
                    <ArrowUp size={12} />
                  </button>
                  <button
                    type="button"
                    aria-label="下移子项"
                    title="下移"
                    disabled={busy || index === orderedChildren.length - 1}
                    onClick={() => moveChild(index, 1)}
                  >
                    <ArrowDown size={12} />
                  </button>
                  <button
                    type="button"
                    aria-label="全部标记完成"
                    title="全部标记完成"
                    disabled={busy || orderedChildren.every((kid) => kid.done)}
                    onClick={() =>
                      void run(async () => {
                        let changed = false;
                        try {
                          for (const kid of orderedChildren) {
                            if (!kid.done) {
                              await service.setTodoDone(kid.id, true);
                              changed = true;
                            }
                          }
                        } finally {
                          if (changed) await onChanged();
                        }
                      })
                    }
                  >
                    <CheckCheck size={12} />
                  </button>
                  <button
                    type="button"
                    aria-label="编辑子项"
                    title="编辑子项"
                    disabled={busy}
                    onClick={() => {
                      setEditingChildId(child.id);
                      setChildEditDraft(child.title);
                      setError("");
                    }}
                  >
                    <Pencil size={12} />
                  </button>
                  <button
                    type="button"
                    aria-label="删除子项"
                    disabled={busy}
                    onClick={() => void run(() => service.deleteTodo(child.id))}
                  >
                    <Trash2 size={12} />
                  </button>
                </div>
              </li>
            ))}
          </ul>
          <form
            className="todo-compose"
            onSubmit={(e) => {
              e.preventDefault();
              addSub();
            }}
          >
            <input
              aria-label="新增子项"
              placeholder="新增子项，回车添加"
              value={subDraft}
              onChange={(e) => setSubDraft(e.target.value)}
            />
            <button
              type="submit"
              className="secondary-button"
              disabled={busy || !subDraft.trim()}
            >
              <Plus size={13} />
              子项
            </button>
          </form>
        </section>
      ) : tab === "progress" ? (
        <section className="todo-subsection">
          {/* Same as the sub-items tab: the tab is the heading, so only the
              status line is left here. */}
          <div className="todo-tab-meta">
            {item.progress.length > 0
              ? `${item.progress.length} 条记录`
              : "每次 push 完写下一条，回顾时能看到过程"}
          </div>
          {item.progress.length > 0 && (
            <ul className="todo-progress-list">
              {/* Newest first: the log is read from the latest push backwards. */}
              {item.progress
                .map((entry, index) => ({ entry, index }))
                .reverse()
                .map(({ entry, index }) => (
                <li key={`${entry.at}-${index}`}>
                  <div>
                    {editingProgressIndex === index ? (
                      <input
                        autoFocus
                        aria-label="修改进展"
                        maxLength={TODO_PROGRESS_MAX}
                        value={progressEditDraft}
                        onChange={(e) => setProgressEditDraft(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            e.preventDefault();
                            saveProgressEdit(index);
                          } else if (e.key === "Escape") {
                            setEditingProgressIndex(null);
                          }
                        }}
                      />
                    ) : (
                      <b
                        role="button"
                        tabIndex={0}
                        title="点击修改进展"
                        onClick={() => {
                          setEditingProgressIndex(index);
                          setProgressEditDraft(entry.text);
                          setError("");
                        }}
                      >
                        {entry.text}
                      </b>
                    )}
                    <small>
                      {formatTodoTime(entry.at)}
                      {editingProgressIndex !== index && " · 点击修改"}
                    </small>
                  </div>
                  {editingProgressIndex === index ? (
                    <button
                      type="button"
                      className="todo-progress-save"
                      aria-label="保存进展修改"
                      disabled={busy}
                      onClick={() => saveProgressEdit(index)}
                    >
                      <Check size={13} />
                    </button>
                  ) : (
                    <button
                      type="button"
                      aria-label="删除这条进展"
                      disabled={busy}
                      onClick={() =>
                        void run(() => service.deleteTodoProgress(item.id, index))
                      }
                    >
                      <Trash2 size={12} />
                    </button>
                  )}
                </li>
              ))}
            </ul>
          )}
          <form
            className="todo-compose"
            onSubmit={(e) => {
              e.preventDefault();
              addProgress();
            }}
          >
            <input
              aria-label="新增进展"
              placeholder="记录进展，回车添加"
              value={progressDraft}
              onChange={(e) => setProgressDraft(e.target.value)}
            />
            <button
              type="submit"
              className="secondary-button"
              disabled={busy || !progressDraft.trim()}
            >
              <Plus size={13} />
              记录
            </button>
          </form>
        </section>
      ) : null}

    </div>
  );
}