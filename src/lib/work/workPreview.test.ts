// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { turnWorkPreview, useWorkPreview, workPreviewOn } from "@/lib/work/workPreview";

describe("the new Work screen's switch", () => {
	afterEach(() => {
		if (!workPreviewOn()) turnWorkPreview();
		localStorage.removeItem("dure-preview-work");
	});

	it("is on until turned off, and keeps where it was turned", () => {
		expect(workPreviewOn()).toBe(true);
		expect(turnWorkPreview()).toBe(false);
		expect(localStorage.getItem("dure-preview-work")).toBe("off");
		expect(turnWorkPreview()).toBe(true);
		expect(localStorage.getItem("dure-preview-work")).toBeNull();
	});

	it("stays on where 0.2.x turned it on", () => {
		localStorage.setItem("dure-preview-work", "on");
		const { result } = renderHook(() => useWorkPreview());
		expect(result.current).toBe(true);
	});

	it("follows another window that turned it", () => {
		const { result } = renderHook(() => useWorkPreview());
		expect(result.current).toBe(true);
		act(() => {
			localStorage.setItem("dure-preview-work", "off");
			window.dispatchEvent(new StorageEvent("storage", { key: "dure-preview-work" }));
		});
		expect(result.current).toBe(false);
	});
});
