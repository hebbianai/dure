/** The request cards in `column`, from the top. */
const cardsIn = (column: HTMLElement): HTMLElement[] => [
  ...column.querySelectorAll<HTMLElement>(":scope > [data-request]"),
];

/** Where `card` begins in `column`'s content. */
const begins = (column: HTMLElement, card: HTMLElement): number =>
  card.getBoundingClientRect().top - column.getBoundingClientRect().top + column.scrollTop;

/**
 * Draws `column`'s request cards anew and keeps where the person reads. The
 * card they read keeps its place while cards above it come and go. When it is
 * gone, the card that took its place is read from its first line. When the
 * column got too short to keep the place, the last card is read from its first
 * line, so no card's answers move under the person's finger unread.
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
  const same = after.find((card) => card.dataset.request === read.dataset.request);
  const next = after.find((card) => !passed.has(card.dataset.request));
  const place = same ? begins(column, same) + into : next ? begins(column, next) : scrollTop;
  column.scrollTop = place;
  // A browser keeps `scrollTop` to whole or device pixels.
  const last = after[after.length - 1];
  if (column.scrollTop < place - 1 && last) column.scrollTop = begins(column, last);
}
