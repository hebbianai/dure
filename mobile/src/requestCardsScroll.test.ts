import { afterEach, describe, expect, it, vi } from "vitest";
import { keepReadingCards } from "./requestCardsScroll";

const VIEW = 300;
const TOP = 400;
const GAP = 8;

/** A column of request cards of the given heights, laid out as a browser
 * would: `scrollTop` stays within what there is. */
function column() {
  const cards = document.createElement("div");
  document.body.append(cards);
  let height = 0;
  let offset = 0;
  Object.defineProperty(cards, "scrollTop", {
    get: () => offset,
    set: (to: number) => {
      offset = Math.max(0, Math.min(to, Math.max(0, height - VIEW)));
    },
  });
  vi.spyOn(cards, "getBoundingClientRect").mockImplementation(() => new DOMRect(0, TOP, 300, VIEW));
  const draw = (requests: readonly [string, number][]) =>
    keepReadingCards(cards, () => {
      let above = 0;
      cards.replaceChildren(
        ...requests.map(([request, tall]) => {
          const card = document.createElement("div");
          card.dataset.request = request;
          const begins = above;
          vi.spyOn(card, "getBoundingClientRect").mockImplementation(
            () => new DOMRect(0, TOP + begins - offset, 300, tall),
          );
          above += tall + GAP;
          return card;
        }),
      );
      height = Math.max(0, above - GAP);
    });
  /** Where `request` begins, from the top of the view. */
  const place = (request: string) =>
    cards.querySelector(`[data-request="${request}"]`)!.getBoundingClientRect().top - TOP;
  return { cards, draw, place };
}

afterEach(() => {
  vi.restoreAllMocks();
  document.body.replaceChildren();
});

describe("keepReadingCards", () => {
  it("keeps the place of the card read while it is drawn again", () => {
    const { cards, draw, place } = column();
    draw([["a", 200], ["b", 400], ["c", 400]]);
    cards.scrollTop = 300;
    draw([["a", 200], ["b", 400], ["c", 400]]);
    expect(cards.scrollTop).toBe(300);
    expect(place("b")).toBe(-92);
  });

  it("reads the card that took the place of the one answered from its first line", () => {
    const { cards, draw, place } = column();
    draw([["a", 200], ["b", 400], ["c", 400]]);
    cards.scrollTop = 300;
    draw([["a", 200], ["c", 400]]);
    expect(place("c")).toBe(0);
    // The first card, read from its top, too.
    cards.scrollTop = 0;
    draw([["c", 400]]);
    expect(cards.scrollTop).toBe(0);
  });

  it("keeps the place of the card read when a card above it goes or comes", () => {
    const { cards, draw, place } = column();
    draw([["a", 200], ["b", 400], ["c", 400]]);
    cards.scrollTop = 700;
    expect(place("c")).toBe(-84);
    draw([["b", 400], ["c", 400]]);
    expect(place("c")).toBe(-84);
    draw([["new", 100], ["b", 400], ["c", 400]]);
    expect(place("c")).toBe(-84);
    draw([["new", 100], ["b", 400], ["c", 400], ["later", 300]]);
    expect(place("c")).toBe(-84);
  });

  it("reads the last card from its first line when the column got too short to keep the place", () => {
    const { cards, draw, place } = column();
    draw([["a", 200], ["b", 400]]);
    cards.scrollTop = 308;
    draw([["a", 200]]);
    expect(place("a")).toBe(0);
    // A tall card above the one answered, out of view or with its end in view.
    for (const scrolled of [600, 408]) {
      draw([["a", 500], ["b", 400]]);
      cards.scrollTop = scrolled;
      draw([["a", 500]]);
      expect(place("a")).toBe(0);
    }
    // The card read is above the one answered, and its end moves down.
    draw([["a", 200], ["b", 600], ["c", 200]]);
    cards.scrollTop = 716;
    expect(place("b")).toBe(-508);
    draw([["a", 200], ["b", 600]]);
    expect(place("b")).toBe(0);
  });

  it("keeps the place when the column stays long enough", () => {
    const { cards, draw, place } = column();
    draw([["a", 200], ["b", 600], ["c", 200]]);
    cards.scrollTop = 300;
    draw([["a", 200], ["b", 600]]);
    expect(place("b")).toBe(-92);
  });

  it("starts at the top when there was nothing to read", () => {
    const { cards, draw } = column();
    draw([]);
    draw([["a", 500]]);
    expect(cards.scrollTop).toBe(0);
  });
});
