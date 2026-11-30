// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import {
	markWindowContentPainted,
	WINDOW_CONTENT_PAINTED_EVENT,
	resetWindowBootForTest,
} from "@/lib/workspace/boot/windowBootState";

afterEach(() => {
	resetWindowBootForTest();
});

describe("windowBootState", () => {
	it("announces the paint on the document exactly once", () => {
		const heard = vi.fn();
		document.addEventListener(WINDOW_CONTENT_PAINTED_EVENT, heard);
		markWindowContentPainted();
		markWindowContentPainted();
		document.removeEventListener(WINDOW_CONTENT_PAINTED_EVENT, heard);
		expect(heard).toHaveBeenCalledTimes(1);
	});
});
