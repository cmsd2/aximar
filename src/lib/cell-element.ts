/**
 * The element of a cell in the notebook on screen.  Hidden notebooks of
 * other tabs stay mounted, and a file opened in two tabs gives both the
 * same cell ids, so a lookup by id alone can find the wrong one.
 */
export function cellElement(cellId: string): Element | null {
  return document.querySelector(`.notebook:not(.notebook-hidden) [data-cell-id="${cellId}"]`);
}
