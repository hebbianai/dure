import { afterEach, describe, expect, it, vi } from "vitest";
import { preserveHomeScroll } from "./homeScroll";

const VIEW = 600;

/** Home with a header, requests and agents of the given heights, laid out as a
 * browser would: `body.scrollTop` stays within what there is. */
function home() {
	document.body.innerHTML =
		'<div class="home"><div class="home__body"></div></div>';
	const body = document.querySelector<HTMLElement>(".home__body")!;
	let height = 0;
	let offset = 0;
	Object.defineProperty(body, "scrollTop", {
		get: () => offset,
		set: (to: number) => {
			offset = Math.max(0, Math.min(to, Math.max(0, height - VIEW)));
		},
	});
	vi.spyOn(body, "getBoundingClientRect").mockImplementation(
		() => new DOMRect(0, 50, 300, VIEW),
	);
	const place = (name: string) =>
		body
			.querySelector(`[data-request="${name}"], [data-session-id="${name}"]`)!
			.getBoundingClientRect().top - 50;
	const draw = (
		requests: readonly [string, number][],
		agents: readonly string[] = ["x", "y", "z"],
	) =>
		preserveHomeScroll(document.body, () => {
			let above = 0;
			const at = (element: HTMLElement, begins: number, tall: number) => {
				vi.spyOn(element, "getBoundingClientRect").mockImplementation(
					() => new DOMRect(0, 50 + begins - offset, 300, tall),
				);
				return element;
			};
			const stack = (
				className: string,
				head: number,
				rows: readonly [Record<string, string>, number][],
			) => {
				const section = document.createElement("section");
				section.className = className;
				const begins = above;
				above += head;
				for (const [data, tall] of rows) {
					const row = document.createElement("div");
					Object.assign(row.dataset, data);
					section.append(at(row, above, tall));
					above += tall;
				}
				return at(section, begins, above - begins);
			};
			body.replaceChildren(
				stack("home__pull", 0, []),
				...(requests.length
					? [
							stack(
								"needs-you",
								40,
								requests.map(([request, tall]) => [{ request }, tall]),
							),
						]
					: []),
				stack(
					"home__list",
					0,
					agents.map((sessionId) => [{ sessionId }, 400]),
				),
			);
			height = above;
		});
	return { body, draw, place };
}

afterEach(() => {
	document.body.replaceChildren();
});

describe("home's place across a render", () => {
	it("reads a request that came into another's place from its start", () => {
		const { body, draw, place } = home();
		draw([
			["a", 900],
			["b", 1000],
		]);
		body.scrollTop = 300;
		draw([["b", 1000]]);
		expect(place("b")).toBe(0);
		// As does one nobody saw before, also with one above it.
		body.scrollTop = 300;
		draw([
			["c", 1000],
			["d", 1000],
		]);
		expect(place("c")).toBe(0);
	});

	it("shows the next request whole when the one above it is answered", () => {
		const { body, draw, place } = home();
		draw([
			["a", 900],
			["b", 300],
		]);
		body.scrollTop = 600;
		expect(place("b")).toBe(340);
		draw([["b", 300]]);
		expect(place("b")).toBe(40);
	});

	it.each([
		["a longer request", "a", 300, 700],
		["a request taller than how far one has read", "a", 900, 1000],
		["the first request, while one reads the agents", "y", 500, 1000],
	] as const)("keeps what is read in its place when %s comes in above", (_, reading, at, tall) => {
		const { body, draw, place } = home();
		const requests: [string, number][] = reading === "a" ? [["a", 1500]] : [];
		draw(requests);
		body.scrollTop = at;
		const before = place(reading);
		draw(requests);
		expect(place(reading)).toBe(before);
		draw([["new", tall], ...requests]);
		expect(place(reading)).toBe(before);
		// And when it goes again.
		draw(requests);
		expect(place(reading)).toBe(before);
	});

	it("stays where it is when the list orders itself anew", () => {
		const { body, draw } = home();
		for (const requests of [[], [["a", 300]]] as [string, number][][]) {
			draw(requests, ["x", "y", "z"]);
			body.scrollTop = 500;
			draw(requests, ["z", "y", "x"]);
			expect(body.scrollTop).toBe(500);
		}
	});

	it("shows what comes in when home stands at its top", () => {
		const { body, draw } = home();
		draw([]);
		draw([["new", 700]]);
		expect(body.scrollTop).toBe(0);
	});
});
