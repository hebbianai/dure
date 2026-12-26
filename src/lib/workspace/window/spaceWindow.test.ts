import { afterEach, describe, expect, it, vi } from "vitest";

const current = vi.hoisted(() => ({ label: undefined as string | undefined }));
vi.mock("@/lib/platform/windowBroadcast", () => ({
	currentWindowLabel: () => current.label,
}));

import {
	onSpaceWindowRequest,
	requestSpaceWindow,
	thisWindowShows,
} from "./spaceWindow";
import { popoutWindowLabel } from "./windowLabel";

const regular = { id: "home" };
const popout = { id: "held", kind: "popout" as const };
const otherWindows = [
	["the main window", "main"],
	["a full window", "win-1751234567890-0"],
	["another popout window", popoutWindowLabel("other")],
	["a session window", "win-session-agent-1"],
] as const;

afterEach(() => {
	current.label = undefined;
});

describe("the Spaces this window shows", () => {
	it.each(otherWindows)("leaves a popout Space to its own window in %s", (_, label) => {
		current.label = label;
		expect(thisWindowShows(popout)).toBe(false);
	});

	it("shows a popout Space in its own window", () => {
		current.label = popoutWindowLabel(popout.id);
		expect(thisWindowShows(popout)).toBe(true);
	});

	it.each(otherWindows)("does not judge a regular Space in %s", (_, label) => {
		current.label = label;
		expect(thisWindowShows(regular)).toBe(true);
	});

	it("shows any Space where there is no window to tell apart", () => {
		expect(thisWindowShows(popout)).toBe(true);
	});

	it("shows a popout Space whose ID can name no window", () => {
		current.label = "main";
		expect(thisWindowShows({ id: "no window/label", kind: "popout" })).toBe(true);
	});
});

describe("a request for a Space's window", () => {
	it("reaches each listener until it stops", () => {
		const first: string[] = [];
		const second: string[] = [];
		const stopFirst = onSpaceWindowRequest((id) => first.push(id));
		const stopSecond = onSpaceWindowRequest((id) => second.push(id));
		requestSpaceWindow("held");
		stopFirst();
		requestSpaceWindow("other");
		stopSecond();
		expect(first).toEqual(["held"]);
		expect(second).toEqual(["held", "other"]);
	});
});
