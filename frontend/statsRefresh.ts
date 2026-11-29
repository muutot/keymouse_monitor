/** Fixed-window coalescing: frequent events cannot postpone a pending refresh. */
export function createStatsRefresh(refresh: () => void, delay = 1200) {
  let timer: ReturnType<typeof setTimeout> | null = null;
  return {
    schedule() {
      if (timer !== null) return;
      timer = setTimeout(() => {
        timer = null;
        refresh();
      }, delay);
    },
    cancel() {
      if (timer !== null) clearTimeout(timer);
      timer = null;
    },
  };
}
