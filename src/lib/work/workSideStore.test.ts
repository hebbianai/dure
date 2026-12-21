import { beforeEach, describe, expect, it } from "vitest";
import { useWorkSideStore } from "@/lib/work/workSideStore";

describe("useWorkSideStore", () => {
	beforeEach(() => {
		useWorkSideStore.setState({ open: false, tab: "work" });
	});

	it("opens at the requested tab, switches tabs, remembers the last tab when closed, and tracks file preview", () => {
		expect(useWorkSideStore.getState()).toMatchObject({
			open: false,
			tab: "work",
			previewFile: null,
		});

		useWorkSideStore.getState().openTab("work");
		expect(useWorkSideStore.getState()).toMatchObject({ open: true, tab: "work" });

		useWorkSideStore.getState().openFilePreview({
			conversation: "org\0dm" as never,
			attachment: {
				id: "f1",
				name: "a.md",
				mediaType: "text/markdown",
				bytes: 10,
				sha256: "a".repeat(64),
			},
			seq: 3,
		});
		expect(useWorkSideStore.getState()).toMatchObject({
			open: true,
			tab: "files",
			previewFile: { seq: 3 },
		});

		useWorkSideStore.getState().clearFilePreview();
		expect(useWorkSideStore.getState().previewFile).toBeNull();

		useWorkSideStore.getState().selectTab("about");
		expect(useWorkSideStore.getState()).toMatchObject({ open: true, tab: "about" });

		useWorkSideStore.getState().close();
		expect(useWorkSideStore.getState()).toMatchObject({
			open: false,
			tab: "about",
			previewFile: null,
		});

		useWorkSideStore.getState().openTab("about");
		expect(useWorkSideStore.getState()).toMatchObject({ open: true, tab: "about" });
	});
});
