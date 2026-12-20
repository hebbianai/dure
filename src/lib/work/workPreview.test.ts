// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { turnWorkPreview, useWorkPreview, workPreviewOn } from "@/lib/work/workPreview";

describe("the new Work screen's switch", () => {
	afterEach(() => {
		if (workPreviewOn()) turnWorkPreview();
	});

	it("is off until turned on, and keeps where it was turned", () => {
		expect(workPreviewOn()).toBe(false);
		expect(turnWorkPreview()).toBe(true);
		expect(localStorage.getItem("dure-preview-work")).toBe("on");
		expect(turnWorkPreview()).toBe(false);
		expect(localStorage.getItem("dure-preview-work")).toBeNull();
	});

	it("follows another window that turned it", () => {
		const { result } = renderHook(() => useWorkPreview());
		expect(result.current).toBe(false);
		act(() => {
			localStorage.setItem("dure-preview-work", "on");
			window.dispatchEvent(new StorageEvent("storage", { key: "dure-preview-work" }));
		});
		expect(result.current).toBe(true);
	});
});
