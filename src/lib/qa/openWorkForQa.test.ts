// @vitest-environment jsdom

import { beforeEach, describe, expect, it } from "vitest";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { openWorkForQa } from "@/lib/qa/openWorkForQa";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";

describe("openWorkForQa", () => {
	beforeEach(() => {
		useWorkNewStore.getState().close();
		useWindowSidebarStore.getState().setTab("spaces");
		useWorkConversationStore.setState({ selected: null, columns: [] });
	});

	it("opens Work, closes the new composer, and selects the requested agent", () => {
		useWorkNewStore.setState({ open: true });

		openWorkForQa("agent-1");

		expect(useWorkNewStore.getState().open).toBe(false);
		expect(useWindowSidebarStore.getState().tab).toBe("work");
		expect(useWorkConversationStore.getState().selected).toBe(
			agentKey(LOCAL_BACKEND_PROFILE, "agent-1"),
		);
	});

	it("opens Work without changing selection when called without an agent id", () => {
		openWorkForQa();

		expect(useWorkNewStore.getState().open).toBe(false);
		expect(useWindowSidebarStore.getState().tab).toBe("work");
		expect(useWorkConversationStore.getState().selected).toBeNull();
	});
});
