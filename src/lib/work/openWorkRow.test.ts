import { expect, it, vi } from "vitest";

vi.mock("@/lib/workspace/window/bringWindowForward", () => ({ bringWindowForward: async () => {} }));

import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { openWorkRow } from "@/lib/work/openWorkRow";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useWorkStartQueueStore } from "@/lib/work/workStartQueueStore";

it("shows a row known only by its key, also while New is open (#3532)", async () => {
	useWorkNewStore.setState({ open: true });
	useWorkStartQueueStore.setState({ selectedKey: "waiting" });
	useWindowSidebarStore.setState({ tab: "spaces" });
	await openWorkRow({ key: "local\nlost" });
	expect(useWorkNewStore.getState().open).toBe(false);
	expect(useWorkStartQueueStore.getState().selectedKey).toBeNull();
	expect(useWorkConversationStore.getState().selected).toBe("local\nlost");
	expect(useWindowSidebarStore.getState().tab).toBe("work");
});
