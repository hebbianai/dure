import { afterEach, describe, expect, it, vi } from "vitest";
import { createChatFrame, logChange } from "./chatFrame";
import { messageRow } from "./chatMessageRow";

describe("logChange", () => {
	it("keeps every row when nothing changed", () => {
		expect(logChange(["a", "b"], ["a", "b"])).toEqual({ dropped: 0, kept: 2 });
	});

	it("keeps every row and adds the appended ones", () => {
		expect(logChange(["a", "b"], ["a", "b", "c", "d"])).toEqual({
			dropped: 0,
			kept: 2,
		});
	});

	it("drops the oldest rows a full window lets go and keeps the rest", () => {
		expect(logChange(["a", "b", "c", "d"], ["c", "d", "e", "f"])).toEqual({
			dropped: 2,
			kept: 2,
		});
	});

	it("draws a changed last row again alone", () => {
		expect(
			logChange(["a", "b", "tool running"], ["a", "b", "tool done"]),
		).toEqual({
			dropped: 0,
			kept: 2,
		});
	});

	it("keeps the longest run when messages repeat", () => {
		expect(logChange(["ok", "ok", "b"], ["ok", "b", "c"])).toEqual({
			dropped: 1,
			kept: 2,
		});
	});

	it("keeps nothing from another conversation, an empty log or an emptied one", () => {
		expect(logChange(["a", "b"], ["x", "y"])).toBeUndefined();
		expect(logChange([], ["a"])).toBeUndefined();
		expect(logChange(["a"], [])).toBeUndefined();
	});
});

describe("the composer", () => {
	afterEach(() => document.body.replaceChildren());

	const mounted = () => {
		const frame = createChatFrame({ top: document.createElement("p"), refresh: () => {}, openLink: () => {} });
		document.body.append(frame.root);
		const field = frame.root.querySelector<HTMLElement>(".chat__field");
		if (!field) throw new Error("no field");
		return { frame, field };
	};
	const press = (target: Element) => {
		const event = new Event("pointerdown", { bubbles: true, cancelable: true });
		target.dispatchEvent(event);
		return event.defaultPrevented;
	};

	it("holds the text and Send in one field, Send at its end", () => {
		const { frame, field } = mounted();
		expect(field.firstElementChild).toBe(frame.input);
		expect(field.lastElementChild).toBe(frame.send);
	});

	it("keeps the keyboard up when Send is pressed, and puts the caret in the text for a press on its edge", () => {
		const { frame, field } = mounted();
		expect(press(frame.send)).toBe(true);
		expect(press(field)).toBe(true);
		expect(press(frame.input)).toBe(false);
		field.click();
		expect(document.activeElement).toBe(frame.input);
	});

	it("shows a hint over the field that the field names, and leaves nothing to read once hidden", () => {
		const { frame } = mounted();
		const hint = () => document.getElementById(frame.input.getAttribute("aria-describedby") ?? "");
		expect(hint()?.hidden).toBe(true);
		frame.showHint("Sends when the agent is free");
		expect(hint()?.hidden).toBe(false);
		expect(hint()?.textContent).toBe("Sends when the agent is free");
		frame.showHint(undefined);
		expect(hint()?.hidden).toBe(true);
		expect(hint()?.textContent).toBe("");
	});

	it("gives each frame its own hint", () => {
		const first = mounted().frame.input.getAttribute("aria-describedby");
		const second = mounted().frame.input.getAttribute("aria-describedby");
		expect(first).not.toBe(second);
	});
});

describe("a conversation that takes no message", () => {
	afterEach(() => document.body.replaceChildren());

	it("stands its closed line where the composer stands, and has no composer", () => {
		const closed = document.createElement("p");
		closed.textContent = "This session ended";
		const frame = createChatFrame({ top: document.createElement("p"), closed, refresh: () => {}, openLink: () => {} });
		document.body.append(frame.root);
		expect(frame.root.lastElementChild).toBe(closed);
		expect(frame.root.querySelector(".chat__composer")).toBeNull();
		expect(frame.root.querySelector(".chat__note")).toBeNull();
		expect(frame.root.querySelector(".chat__hint")).toBeNull();
	});
});

describe("a link in a message", () => {
	it("opens through the chat's openLink, in every chat the frame draws", () => {
		const openLink = vi.fn();
		const frame = createChatFrame({ top: document.createElement("p"), refresh: () => {}, openLink });
		frame.showRows([
			{ key: "a", draw: () => messageRow("agent", "See [the PR](https://example.com/pull/1).", false, async () => true) },
		]);
		frame.root.querySelector<HTMLElement>("[data-message-link]")?.click();
		expect(openLink).toHaveBeenCalledWith("https://example.com/pull/1");
	});
});
