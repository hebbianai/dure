/** The request cards in `column`, from the top. */
const cardsIn = (column: HTMLElement): HTMLElement[] => [
  ...column.querySelectorAll<HTMLElement>(":scope > [data-request]"),
];

/**
 * Draws `column`'s request cards anew and keeps where the person reads. The
 * card they read keeps its place while cards above it come and go. When it is
 * gone, the card that took its place is read from its first line.
 */
export function keepReadingCards(column: HTMLElement, draw: () => void): void {
  const scrollTop = column.scrollTop;
  const before = cardsIn(column);
  const viewTop = column.getBoundingClientRect().top;
  const index = before.findIndex((card) => card.getBoundingClientRect().bottom > viewTop);
  const read = before[index];
  const into = read ? viewTop - read.getBoundingClientRect().top : 0;
  const passed = new Set(before.slice(0, Math.max(index, 0)).map((card) => card.dataset.request));
  draw();
  column.scrollTop = scrollTop;
  if (!read) return;
  const after = cardsIn(column);
  const now = column.getBoundingClientRect().top;
  const same = after.find((card) => card.dataset.request === read.dataset.request);
  if (same) {
    column.scrollTop += same.getBoundingClientRect().top - now + into;
    return;
  }
  const next = after.find((card) => !passed.has(card.dataset.request));
  if (next) column.scrollTop += next.getBoundingClientRect().top - now;
}
