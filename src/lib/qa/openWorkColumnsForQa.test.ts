// @vitest-environment jsdom

import { beforeEach, describe, expect, it } from "vitest";
import { openWorkColumnsForQa } from "@/lib/qa/openWorkColumnsForQa";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { turnWorkPreview, workPreviewOn } from "@/lib/work/workPreview";

describe("openWorkColumnsForQa", () => {
	beforeEach(() => {
		if (!workPreviewOn()) turnWorkPreview();
		useWorkNewStore.getState().close();
		useWindowSidebarStore.getState().setTab("spaces");
	});

	it("switches Work to the classic columns view and closes the new composer", () => {
		useWorkNewStore.setState({ open: true });
		expect(workPreviewOn()).toBe(true);
		expect(useWorkNewStore.getState().open).toBe(true);

		openWorkColumnsForQa();

		expect(workPreviewOn()).toBe(false);
		expect(useWorkNewStore.getState().open).toBe(false);
		expect(useWindowSidebarStore.getState().tab).toBe("work");
	});

	it("is idempotent when called after Work columns are already active", () => {
		openWorkColumnsForQa();
		openWorkColumnsForQa();

		expect(workPreviewOn()).toBe(false);
		expect(useWindowSidebarStore.getState().tab).toBe("work");
	});
});
