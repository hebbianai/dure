import { beforeEach, describe, expect, it } from "vitest";
import { useWorkSideStore, workSideTabBeside } from "@/lib/work/workSide";

describe("the right side of a Work conversation", () => {
	beforeEach(() => {
		useWorkSideStore.setState({ open: false, tab: "work" });
	});

	it("opens at the tab it is asked for", () => {
		useWorkSideStore.getState().show("about");

		expect(useWorkSideStore.getState()).toMatchObject({ open: true, tab: "about" });
	});

	it("keeps its tab while it is closed", () => {
		useWorkSideStore.getState().show("about");
		useWorkSideStore.getState().close();

		expect(useWorkSideStore.getState()).toMatchObject({ open: false, tab: "about" });
	});

	it("steps from the last tab to the first, and back", () => {
		expect(workSideTabBeside("work", 1)).toBe("about");
		expect(workSideTabBeside("about", 1)).toBe("work");
		expect(workSideTabBeside("work", -1)).toBe("about");
	});
});
