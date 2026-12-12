import { afterEach, describe, expect, it, vi } from "vitest";
import { preserveHomeScroll } from "./homeScroll";

/** Home with cards of the given heights, laid out as a browser would. */
function home(): {
	body: HTMLElement;
	draw(cards: readonly [string, number][]): void;
} {
	document.body.innerHTML =
		'<div class="home"><div class="home__body"></div></div>';
	const body = document.querySelector<HTMLElement>(".home__body")!;
	return {
		body,
		draw: (cards) =>
			preserveHomeScroll(document.body, () => {
				let above = 0;
				body.replaceChildren(
					...cards.map(([request, height]) => {
						const card = document.createElement("div");
						card.dataset.request = request;
						const begins = above;
						above += height;
						vi.spyOn(card, "getBoundingClientRect").mockImplementation(
							() => new DOMRect(0, begins - body.scrollTop, 300, height),
						);
						return card;
					}),
				);
			}),
	};
}

afterEach(() => {
	document.body.replaceChildren();
});

describe("home's place across a render", () => {
	it("reads a request that came into another's place from its start", () => {
		const { body, draw } = home();
		draw([
			["a", 900],
			["b", 800],
			["c", 100],
		]);
		body.scrollTop = 500;
		draw([
			["b", 800],
			["c", 100],
		]);
		expect(body.scrollTop).toBe(0);
		// As does one nobody saw before.
		body.scrollTop = 500;
		draw([
			["d", 700],
			["c", 100],
		]);
		expect(body.scrollTop).toBe(0);
	});

	it("stays where the person reads", () => {
		const { body, draw } = home();
		draw([
			["a", 900],
			["b", 800],
		]);
		body.scrollTop = 500;
		draw([
			["a", 900],
			["b", 800],
		]);
		expect(body.scrollTop).toBe(500);
		// A request that came in above what is in view does not pull it up.
		draw([
			["new", 200],
			["a", 900],
			["b", 800],
		]);
		expect(body.scrollTop).toBe(500);
	});
});
