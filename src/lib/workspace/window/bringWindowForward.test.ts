import { describe, expect, it, vi } from "vitest";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";

describe("bringWindowForward", () => {
	it("shows, unminimizes and focuses the window, each step tried after one fails", async () => {
		const steps: string[] = [];
		const window = {
			show: vi.fn(async () => {
				steps.push("show");
				throw new Error("not allowed");
			}),
			unminimize: vi.fn(async () => {
				steps.push("unminimize");
			}),
			setFocus: vi.fn(async () => {
				steps.push("focus");
			}),
		};
		await bringWindowForward(window);
		expect(steps).toEqual(["show", "unminimize", "focus"]);
	});
});
