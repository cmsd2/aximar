/**
 * The notebook tabs whose views stay mounted, most recently used first:
 * the active tab, then the tabs used before it, up to limit.  Switching
 * back to a mounted tab shows its view as it was, without drawing its
 * cells and charts again.  Closed tabs drop out.  The active tab always
 * stays, even with a limit below 1.
 */
export function keepMounted(
  previous: readonly string[],
  active: string | null,
  open: readonly string[],
  limit: number,
): string[] {
  const isOpen = new Set(open);
  const front = active !== null && isOpen.has(active) ? [active] : [];
  const rest = previous.filter((id) => id !== active && isOpen.has(id));
  return [...front, ...rest].slice(0, Math.max(1, limit));
}

export function sameIds(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((id, i) => id === b[i]);
}
