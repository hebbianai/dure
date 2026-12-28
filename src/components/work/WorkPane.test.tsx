// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	listProviderConversations: vi.fn(),
	loadProviderConversationDetails: vi.fn(),
}));

vi.mock("@/lib/agents/providerConversationDiscovery", () => ({
	listProviderConversations: mocks.listProviderConversations,
	loadProviderConversationDetails: mocks.loadProviderConversationDetails,
}));

import { WorkImportSessionDialogHost } from "@/components/work/WorkImportSessionDialog";
import { WorkPane } from "@/components/work/WorkPane";
import { setLang, t } from "@/lib/i18n";
import { resetRecentSessionHistoryForTests } from "@/lib/sessions/recentSessionHistoryResource";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkImportSessionStore } from "@/lib/work/workImportSessionStore";
import { DEFAULT_WORK_LIST_VIEW_OPTIONS } from "@/lib/work/workListViewOptions";
import { useWorkListViewStore } from "@/lib/work/workListViewStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";

const initialStore = useStore.getState();

beforeEach(() => {
	resetRecentSessionHistoryForTests();
	setLang("en");
	useStore.setState(initialStore, true);
	useWorkConversationStore.setState({ query: null, all: false });
	useWorkListViewStore.setState(DEFAULT_WORK_LIST_VIEW_OPTIONS);
	useWorkNewStore.setState({ open: false, choices: null });
	useWorkImportSessionStore.setState({ open: false, initialQuery: "", nonce: 0 });
	mocks.listProviderConversations.mockResolvedValue([]);
	mocks.loadProviderConversationDetails.mockResolvedValue({
		subagents: [],
		totalCount: 0,
	});
});

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	useWorkImportSessionStore.setState({ open: false, initialQuery: "", nonce: 0 });
	useStore.setState(initialStore, true);
});

describe("WorkPane past CLI session import entry (#4620)", () => {
	it("opens the past CLI session dialog from the Work organize menu without crowding the header", async () => {
		render(
			<>
				<WorkPane />
				<WorkImportSessionDialogHost />
			</>,
		);

		const organizeButton = screen.getByRole("button", {
			name: t("work.list.view.label"),
		});
		fireEvent.keyDown(organizeButton, { key: "Enter" });

		const importItem = await screen.findByRole("menuitem", {
			name: t("work.importSession.action"),
		});
		fireEvent.click(importItem);

		await waitFor(() =>
			expect(
				screen.getByRole("dialog", { name: t("work.importSession.title") }),
			).toBeTruthy(),
		);
	});
});
