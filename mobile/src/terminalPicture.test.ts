import { beforeEach, describe, expect, it } from "vitest";
import { createTerminalPicture } from "./terminalPicture";

/** A terminal's screen: its header, and its rows on the stage. */
function screenOf(name: string) {
	const page = document.createElement("div");
	page.innerHTML = `<header class="session__header">${name}</header><div class="stage"><div class="session__terminal"><p class="terminal-viewport-row">${name}</p></div></div>`;
	document.body.append(page);
	return page;
}

/** What an attach draws first: a stage, and a host with no rows yet. */
function attached() {
	const stage = document.createElement("div");
	const host = document.createElement("div");
	stage.append(host);
	document.body.append(stage);
	return { stage, host };
}

const drawnOver = (stage: HTMLElement) => stage.querySelector<HTMLElement>(".session__terminal--picture");

function draw(host: HTMLElement) {
	const row = document.createElement("p");
	row.className = "terminal-viewport-row";
	host.append(row);
}

describe("a terminal's picture", () => {
	beforeEach(() => document.body.replaceChildren());

	function leftFor(name: string) {
		const picture = createTerminalPicture();
		const page = screenOf(name);
		page.querySelector(".session__terminal")!.scrollTop = 40;
		picture.drawn(name, page);
		picture.left(true);
		return { picture, page };
	}

	it("stands until the terminal attached again draws its first rows", async () => {
		const { picture, page } = leftFor("one");
		expect(picture.of("one")).toBe(page);
		const { stage, host } = attached();
		picture.cover("one", stage, host);
		await Promise.resolve();
		expect(drawnOver(stage)?.textContent).toBe("one");
		expect(drawnOver(stage)?.inert).toBe(true);
		draw(host);
		await Promise.resolve();
		expect(drawnOver(stage)).toBeNull();
	});

	it("moves to the new stage when the screen is drawn again before that", async () => {
		const { picture } = leftFor("one");
		const first = attached();
		picture.cover("one", first.stage, first.host);
		picture.drawn("one", first.stage);
		const next = attached();
		next.stage.replaceChildren(first.host);
		picture.stay(next.stage);
		await Promise.resolve();
		expect(drawnOver(next.stage)?.scrollTop).toBe(40);
		draw(first.host);
		await Promise.resolve();
		expect(drawnOver(next.stage)).toBeNull();
		picture.stay(next.stage);
		expect(drawnOver(next.stage)).toBeNull();
	});

	it("is never shown for another terminal, nor kept after one was asked for", () => {
		const { picture } = leftFor("one");
		const { stage, host } = attached();
		picture.cover("two", stage, host);
		expect(drawnOver(stage)).toBeNull();
		expect(picture.of("two")).toBeUndefined();
		expect(picture.of("one")).toBeUndefined();
	});

	it("goes when its terminal is let go of before a row was drawn", () => {
		const { picture } = leftFor("one");
		const { stage, host } = attached();
		picture.cover("one", stage, host);
		picture.drawn("one", stage);
		picture.left(false);
		expect(drawnOver(stage)).toBeNull();
	});
});
