// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { closeWebViewMenu } from "@/lib/ui/webViewMenu";

/** Right-clicks `selector` in `html`; says whether the web view's menu opens. */
function menuOpens(html: string, selector: string, at = { x: 5, y: 5 }): boolean {
	document.body.innerHTML = html;
	return document
		.querySelector(selector)!
		.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: at.x, clientY: at.y }));
}

function select(left: number, top: number, right: number, bottom: number): void {
	vi.spyOn(document, "getSelection").mockReturnValue({
		isCollapsed: false,
		rangeCount: 1,
		getRangeAt: () => ({ getClientRects: () => [{ left, top, right, bottom }] }),
		toString: () => "words",
	} as unknown as Selection);
}

describe("closeWebViewMenu", () => {
	window.addEventListener("contextmenu", closeWebViewMenu);

	afterEach(() => {
		vi.restoreAllMocks();
		document.body.innerHTML = "";
	});

	it("keeps the menu closed on an empty place and a button", () => {
		expect(menuOpens("<main></main>", "main")).toBe(false);
		expect(menuOpens("<button><svg></svg></button>", "svg")).toBe(false);
	});

	it("leaves a text field its editing items", () => {
		expect(menuOpens("<textarea></textarea>", "textarea")).toBe(true);
		expect(menuOpens("<input>", "input")).toBe(true);
		expect(menuOpens("<input type='search'>", "input")).toBe(true);
		expect(menuOpens("<div contenteditable='true'><p>Draft</p></div>", "p")).toBe(true);
	});

	it("keeps it closed on an input or an editor nobody can type in", () => {
		expect(menuOpens("<input type='checkbox'>", "input")).toBe(false);
		expect(menuOpens("<div contenteditable='false'><p>Read only</p></div>", "p")).toBe(false);
		// Folded code: a mark nobody types in, inside an editor.
		expect(menuOpens("<div contenteditable='true'><span contenteditable='false'>…</span></div>", "span")).toBe(false);
	});

	it("keeps it closed on a link, whose Open Link would replace the app, selected or not", () => {
		const link = "<a href='https://example.com/'><b>Link</b><img alt='' src='data:,'></a>";
		expect(menuOpens(link, "b")).toBe(false);
		expect(menuOpens(link, "img")).toBe(false);
		select(0, 0, 40, 16);
		expect(menuOpens(link, "b")).toBe(false);
	});

	it("leaves a picture its Copy Image", () => {
		expect(menuOpens("<img alt='' src='data:,'>", "img")).toBe(true);
		// Still loading: there is no picture to copy yet.
		expect(menuOpens("<img alt='Chart'>", "img")).toBe(false);
	});

	it("leaves selected words their Copy, and only those words", () => {
		select(0, 0, 40, 16);
		expect(menuOpens("<p>words</p>", "p", { x: 20, y: 8 })).toBe(true);
		expect(menuOpens("<p>words</p>", "p", { x: 200, y: 8 })).toBe(false);
	});

	it("leaves the app's own menu alone", () => {
		const event = new MouseEvent("contextmenu", { cancelable: true });
		event.preventDefault();
		const preventDefault = vi.spyOn(event, "preventDefault");
		closeWebViewMenu(event);
		expect(preventDefault).not.toHaveBeenCalled();
	});
});
