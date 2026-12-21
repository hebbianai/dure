// @vitest-environment jsdom

import { act, cleanup, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";

const listed = vi.hoisted(() => ({
	value: { rows: [] as WorkRow[], shown: 0, selected: undefined as WorkRow | undefined, waiting: false },
}));
vi.mock("@/components/work/useWorkConversations", () => ({
	useWorkConversations: () => listed.value,
}));
vi.mock("@/components/work/WorkDirectConversation", () => ({
	WorkConversationSource: ({ children }: { children: ReactNode }) => children,
	WorkDirectConversation: ({ row, reading }: { row?: WorkRow; reading?: boolean }) => (
		<p data-testid="shown">{reading ? "reading" : (row?.key ?? "none")}</p>
	),
}));
vi.mock("@/components/work/WorkDetail", () => ({ WorkDetailColumn: () => null, WorkDetailEmpty: () => null }));
vi.mock("@/components/work/WorkList", () => ({ WorkList: () => null }));
vi.mock("@/components/workspace/WindowContentPainted", () => ({ WindowContentPainted: () => null }));
vi.mock("@/lib/work/workPreview", () => ({ useWorkPreview: () => true, workPreviewOn: () => true }));
vi.mock("@/lib/workspace/window/bringWindowForward", () => ({ bringWindowForward: async () => {} }));

import { WorkMain } from "@/components/work/WorkMain";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { openWorkConversation } from "@/lib/work/openWorkConversation";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

const row = (key: string): WorkRow => ({ key, waits: true });
const place = { organization: "org-personal", conversation: "cnv-agent" };

beforeEach(() => {
	useWorkConversationStore.setState({ selected: "local\nother", opening: null });
	useWindowSidebarStore.getState().setTab("spaces");
});
afterEach(cleanup);

describe("Work opened on an agent's conversation from its alert (#3105)", () => {
	it("shows Work, waits for the list to have the conversation, then keeps it chosen", async () => {
		await openWorkConversation(place);
		expect(useWindowSidebarStore.getState().tab).toBe("work");
		expect(useWorkConversationStore.getState().opening).toEqual({ ...place, fresh: true });

		// The list is still read: nothing else is chosen meanwhile.
		listed.value = { rows: [row("local\nother")], shown: 1, selected: undefined, waiting: true };
		const { rerender } = render(<WorkMain />);
		expect(screen.getByTestId("shown").textContent).toBe("reading");
		expect(useWorkConversationStore.getState()).toMatchObject({ selected: "local\nother", opening: { ...place, fresh: true } });

		// It has it: the conversation shows and stays the one chosen.
		const asked = row("server-a\nagent");
		listed.value = { rows: [row("local\nother"), asked], shown: 2, selected: asked, waiting: false };
		act(() => rerender(<WorkMain />));
		expect(screen.getByTestId("shown").textContent).toBe("server-a\nagent");
		expect(useWorkConversationStore.getState()).toMatchObject({ selected: "server-a\nagent", opening: null });
	});

	it("gives up once the list was read without it, on what was chosen before", async () => {
		await openWorkConversation(place);
		const before = row("local\nother");
		listed.value = { rows: [before], shown: 1, selected: before, waiting: false };
		render(<WorkMain />);
		expect(screen.getByTestId("shown").textContent).toBe("local\nother");
		expect(useWorkConversationStore.getState()).toMatchObject({ selected: "local\nother", opening: null });
	});
});
