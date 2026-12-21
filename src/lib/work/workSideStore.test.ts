import { beforeEach, describe, expect, it } from "vitest";
import { useWorkSideStore } from "@/lib/work/workSideStore";

describe("useWorkSideStore", () => {
	beforeEach(() => {
		useWorkSideStore.setState({ open: false, tab: "work" });
	});

	it("opens at the requested tab, switches tabs, and remembers the last tab when closed", () => {
		expect(useWorkSideStore.getState()).toMatchObject({ open: false, tab: "work" });

		useWorkSideStore.getState().openTab("work");
		expect(useWorkSideStore.getState()).toMatchObject({ open: true, tab: "work" });

		useWorkSideStore.getState().selectTab("about");
		expect(useWorkSideStore.getState()).toMatchObject({ open: true, tab: "about" });

		useWorkSideStore.getState().close();
		expect(useWorkSideStore.getState()).toMatchObject({ open: false, tab: "about" });

		useWorkSideStore.getState().openTab("about");
		expect(useWorkSideStore.getState()).toMatchObject({ open: true, tab: "about" });
	});
});
