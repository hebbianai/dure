import { afterEach, describe, expect, it, vi } from "vitest";
import { preserveHomeScroll, showRequest } from "./homeScroll";

const VIEW = 600;

/** Home with requests and agents of the given heights in its list, and a
 * notice above it, laid out as a browser would: `body.scrollTop` stays within
 * what there is. */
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
		notice = 0,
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
				tag: string,
				data: Record<string, string>,
				head: number,
				rows: readonly [Record<string, string>, number][],
			) => {
				const section = document.createElement(tag);
				Object.assign(section.dataset, data);
				const begins = above;
				above += head;
				for (const [row$, tall] of rows) {
					const row = document.createElement("li");
					Object.assign(row.dataset, row$);
					section.append(at(row, above, tall));
					above += tall;
				}
				return at(section, begins, above - begins);
			};
			body.replaceChildren(
				stack("div", {}, 0, []),
				...(notice ? [stack("p", {}, notice, [])] : []),
				// The requests wait first in the list, as the rows that wait do.
				stack("ul", { list: "rest" }, 0, [
					...requests.map(([request, tall]): [Record<string, string>, number] => [{ request }, tall]),
					...agents.map((sessionId): [Record<string, string>, number] => [{ sessionId }, 400]),
				]),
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
		// And the list, when no request is left.
		body.scrollTop = 300;
		draw([]);
		expect(place("x")).toBe(0);
	});

	it("shows the next request whole when the one above it is answered", () => {
		const { body, draw, place } = home();
		draw([
			["a", 900],
			["b", 300],
		]);
		body.scrollTop = 600;
		expect(place("b")).toBe(300);
		draw([["b", 300]]);
		expect(place("b")).toBe(0);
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

	it("brings a request into view when it isn't whole there", () => {
		const { body, draw, place } = home();
		draw([
			["a", 500],
			["b", 300],
		]);
		expect(showRequest(document.body, "a")).toBe(true);
		expect(body.scrollTop).toBe(0);
		expect(showRequest(document.body, "b")).toBe(true);
		expect(place("b")).toBe(0);
		expect(showRequest(document.body, "gone")).toBe(false);
		expect(place("b")).toBe(0);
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

	it("keeps the next request in its place when the last of the one above it goes", () => {
		const { body, draw, place } = home();
		const [z, a, b]: [string, number][] = [
			["z", 900],
			["a", 800],
			["b", 1200],
		];
		draw([z, a, b]);
		body.scrollTop = 900 + 800 - 10;
		expect(place("b")).toBe(10);
		draw([z, b]);
		expect(place("b")).toBe(10);
		// At the answers of "a", it is "a" one reads: "z" follows from its start.
		draw([z, a, b]);
		body.scrollTop = 900 + 800 - 400;
		draw([z, b]);
		expect(place("z")).toBe(0);
	});

	it("keeps the list in its place as a notice comes and goes above it", () => {
		const { body, draw, place } = home();
		draw([]);
		body.scrollTop = 300;
		expect(place("x")).toBe(-300);
		draw([], undefined, 200);
		expect(place("x")).toBe(-300);
		draw([], undefined, 350);
		expect(place("x")).toBe(-300);
	});

	it("stays where it stands just below its top, so what comes in shows", () => {
		const { body, draw, place } = home();
		draw([]);
		body.scrollTop = 20;
		draw([["new", 300]]);
		expect(place("new")).toBe(-20);
	});

	it("shows what comes in when home stands at its top", () => {
		const { body, draw } = home();
		draw([]);
		draw([["new", 700]]);
		expect(body.scrollTop).toBe(0);
	});
});

describe("the focus across a render", () => {
	afterEach(() => {
		document.body.innerHTML = "";
	});

	/** A chat with one request and its answer. It keeps its nodes. */
	function chat(request: string) {
		const root = document.createElement("section");
		root.className = "chat";
		const ask = (id: string) => {
			root.innerHTML = `<div data-request="${id}"><button>Allow once</button></div>`;
		};
		ask(request);
		return { root, ask, allow: () => root.querySelector("button")! };
	}
	/** Home's rows beside `beside`, as a wide window shows them. */
	const draw = (beside: HTMLElement, rows: readonly string[] = ["one"]) => {
		document.body.innerHTML = `<div class="home"><div class="home__body">${rows
			.map((id) => `<button data-session-id="${id}">${Math.random()}</button>`)
			.join("")}</div></div>`;
		document.body.append(beside);
	};
	const render = (redraw: () => void) =>
		preserveHomeScroll(document.body, redraw);

	it("goes back to the chat's own button, which the render kept", () => {
		const { root, allow } = chat("a");
		// Two questions of one request can offer the same answer.
		allow().after(allow().cloneNode(true));
		draw(root);
		const button = root.querySelectorAll("button")[1];
		button.focus();
		render(() => draw(root));
		expect(document.activeElement).toBe(button);
	});

	it("goes to no other request's answer, in the same chat or in the next one", () => {
		const first = chat("a");
		draw(first.root);
		first.allow().focus();
		render(() => {
			first.ask("b");
			draw(first.root);
		});
		expect(document.activeElement).toBe(document.body);
		// Two agents' requests can count to the same id.
		first.allow().focus();
		const next = chat("b");
		render(() => draw(next.root));
		expect(document.activeElement).toBe(document.body);
		expect(next.allow().isConnected).toBe(true);
	});

	it("goes back to a row by its session, in the list it was in", () => {
		const { root } = chat("a");
		const rows = () =>
			[...document.querySelectorAll<HTMLElement>("[data-session-id]")];
		draw(root, ["one", "two"]);
		rows()[1].focus();
		render(() => draw(root, ["two", "one"]));
		expect(document.activeElement).toBe(rows()[0]);
		// The same agent in the list and, after it, in a second list.
		const second = () => {
			const open = document.createElement("section");
			open.innerHTML = '<button data-session-id="two">two</button>';
			return open;
		};
		draw(second(), ["one", "two"]);
		rows()[2].focus();
		render(() => draw(second(), ["one", "two"]));
		expect(document.activeElement).toBe(rows()[2]);
	});

	it("goes to a key of the same session's terminal only", () => {
		const keys = (session: string) => {
			const open = document.createElement("section");
			open.dataset.opened = session;
			open.innerHTML = "<button>Esc</button>";
			return open;
		};
		const key = () => document.querySelector("[data-opened] button");
		draw(keys("one"));
		(key() as HTMLElement).focus();
		render(() => draw(keys("one")));
		expect(document.activeElement).toBe(key());
		render(() => draw(keys("two")));
		expect(document.activeElement).toBe(document.body);
	});

	it("keeps the results position while a narrow window hides the sidebar", () => {
		const list = (hidden: boolean) => {
			document.body.innerHTML = `<div class="${hidden ? "workspace--detail" : "workspace"}"><input class="work-search__input"><div class="home__body"><ul data-list="messages"></ul></div></div>`;
			vi.spyOn(body(), "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 300, VIEW));
			vi.spyOn(body().querySelector("ul")!, "getBoundingClientRect").mockImplementation(
				() => new DOMRect(0, 23 - body().scrollTop, 300, 1200),
			);
		};
		const body = () => document.querySelector<HTMLElement>(".home__body")!;
		list(false);
		body().scrollTop = 280;
		render(() => list(true));
		// The hidden drawer still has a scroll range while a conversation is open.
		expect(body().scrollTop).toBe(280);
		render(() => list(false));
		expect(body().scrollTop).toBe(280);
	});

	it("goes back to the Search scope it was on, not from the list into Search", () => {
		const scopes = (search: boolean) => {
			document.body.innerHTML = `<div class="home">${search ? '<input class="work-search__input">' : ""}<div class="home__body"><button class="work-scope">Waiting</button></div></div>`;
		};
		const scope = () => document.querySelector<HTMLElement>(".work-scope");
		scopes(true);
		scope()?.focus();
		render(() => scopes(true));
		expect(document.activeElement).toBe(scope());
		scopes(false);
		scope()?.focus();
		render(() => scopes(true));
		expect(document.activeElement).toBe(document.body);
	});
});
