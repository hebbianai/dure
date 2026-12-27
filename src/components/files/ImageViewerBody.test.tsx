// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ImageViewerBody } from "@/components/files/ImageViewerBody";
import { t } from "@/lib/i18n";

afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
});

describe("ImageViewerBody", () => {
	it("tracks the fitted width while resizing and zooms from the new scale", () => {
		let resize: () => void;
		const disconnect = vi.fn();
		vi.stubGlobal("ResizeObserver", class {
			constructor(measure: () => void) { resize = measure; }
			observe() {}
			disconnect = disconnect;
		});
		render(<ImageViewerBody src="data:image/png;base64,AA==" name="preview.png" />);
		const img = screen.getByRole("img");
		let width = 415;
		Object.defineProperties(img, {
			naturalWidth: { value: 1960 },
			naturalHeight: { value: 760 },
			clientWidth: { get: () => width },
		});
		fireEvent.load(img);
		expect(screen.getByRole("button", { name: "21%" })).toBeTruthy();
		width = 575;
		act(() => resize());
		expect(screen.getByRole("button", { name: "29%" })).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("panels.imageViewer.zoomIn") }));
		expect(screen.getByRole("button", { name: "37%" })).toBeTruthy();
		expect(disconnect).toHaveBeenCalled();
	});

	it("keeps the image centered via flex and auto margins when zoomed instead of snapping top-left", () => {
		render(<ImageViewerBody src="data:image/png;base64,AA==" name="shot.png" />);
		const img = screen.getByRole("img", { name: "shot.png" });
		const container = img.parentElement as HTMLDivElement;

		Object.defineProperty(img, "naturalWidth", { value: 1200, configurable: true });
		Object.defineProperty(img, "naturalHeight", { value: 800, configurable: true });
		Object.defineProperty(img, "clientWidth", { value: 480, configurable: true });
		fireEvent.load(img);

		// Zoom out from fit (40% -> 32%): picture is smaller than the container
		// and must remain centered rather than snapping to top-left.
		fireEvent.click(screen.getByRole("button", { name: t("panels.imageViewer.zoomOut") }));

		expect(container.className).toContain("flex");
		expect(container.className).toContain("overflow-auto");
		expect(container.className).toContain("p-4");
		expect(container.className).not.toContain("items-center");
		expect(container.className).not.toContain("justify-center");
		expect(img.className).toContain("m-auto");
		expect(img.className).toContain("shrink-0");
		expect(img.className).toContain("max-w-none");
	});

	it("preserves the viewport center scroll position when zooming into an overflowing image", () => {
		render(<ImageViewerBody src="data:image/png;base64,AA==" name="shot.png" />);
		const img = screen.getByRole("img", { name: "shot.png" });
		const container = img.parentElement as HTMLDivElement;

		Object.defineProperty(img, "naturalWidth", { value: 2000, configurable: true });
		Object.defineProperty(img, "naturalHeight", { value: 1200, configurable: true });
		Object.defineProperty(img, "clientWidth", { value: 400, configurable: true });
		fireEvent.load(img);

		Object.defineProperty(container, "clientWidth", { value: 400, configurable: true });
		Object.defineProperty(container, "clientHeight", { value: 300, configurable: true });
		Object.defineProperty(container, "scrollWidth", { value: 2000, configurable: true });
		Object.defineProperty(container, "scrollHeight", { value: 1200, configurable: true });

		// Jumping from fit to 100% centers the scroll window on the middle of the image.
		fireEvent.click(screen.getByRole("button", { name: "20%" }));
		expect(container.scrollLeft).toBe(800);
		expect(container.scrollTop).toBe(450);
	});
});
