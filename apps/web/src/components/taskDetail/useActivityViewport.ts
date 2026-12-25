// A wrapped toolbar on a short reader must leave room to inspect events.
// Once it scrolls away, the scrollport itself defines the visible top.
export function activityEdge(port: Element, controls: HTMLElement) {
  return Math.max(port.getBoundingClientRect().top, controls.getBoundingClientRect().bottom);
}

// The list is ordered, so only measure the rows on either side of the viewport.
// A collapsed group represents its full sequence range.
export function boundaryRow(rows: HTMLCollection, y: number, first: boolean): Element | null {
  let low = 0;
  let high = rows.length;
  while (low < high) {
    const mid = (low + high) >>> 1;
    const rect = rows[mid].getBoundingClientRect();
    if (first ? rect.bottom <= y : rect.top < y) low = mid + 1;
    else high = mid;
  }
  const row = rows[first ? low : low - 1];
  if (!row) return null;
  const group = row.querySelector(':scope > details[open] > :is(.activity-children, .activity-round-events), :scope > .activity-round-events');
  if (group && group.getBoundingClientRect().top < y && group.getBoundingClientRect().bottom > y) {
    return boundaryRow(group.children, y, first);
  }
  return row;
}
