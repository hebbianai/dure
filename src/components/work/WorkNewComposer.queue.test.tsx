// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useWorkStartQueueStore } from "@/lib/work/workStartQueueStore";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { Provider } from "@/types";

const fixture = vi.hoisted(() => ({
	limited: false,
	offline: false,
	profile: "local" as string | undefined,
	showToast: vi.fn(),
}));

vi.mock("@/lib/toast", async (original) => ({
	...(await original<typeof import("@/lib/toast")>()),
	showToast: fixture.showToast,
}));
vi.mock("./useWorkNew", async () => {
	const { useWorkNewStore } = await import("@/lib/work/workNewStore");
	const checkout = await import("@/lib/work/newAgentCheckout");
	return {
		useWorkNew: () => {
			const store = useWorkNewStore();
			const choices = store.choices!;
			return {
				...store,
				project: undefined,
				projects: [],
				folder: checkout.newAgentFolder(choices, []),
				checkout: checkout.chosenCheckout(choices),
				hosts: [],
				providers: ["claude", "codex"] as Provider[],
				installed: ["claude", "codex"] as Provider[],
				installedDetected: true,
				firstLocalChatNoticeKey: undefined,
				activeSpaceId: "space-1",
				conversations: { rows: [] },
				lead: undefined,
				limited: fixture.limited,
				offline: fixture.offline,
				isRepo: true,
				profile: fixture.profile,
				inspectChosenFolder: vi.fn(),
				show: vi.fn(),
			};
		},
	};
});
vi.mock("./useWorkProviderInstall", () => ({
	useWorkProviderInstall: () => vi.fn(),
}));
vi.mock("./useNewAgentName", () => ({
	useNewAgentName: () => "Task name",
}));
vi.mock("./WorkNewRunLine", () => ({
	WorkNewRunLine: ({ error }: { error?: string }) => <span>{error}</span>,
}));
vi.mock("./WorkNewRecovery", () => ({
	WorkNewRecovery: () => null,
}));
vi.mock("./useWorkConversations", () => ({ useRowName: () => "" }));
vi.mock("@/components/ssh/SshHostDialogs", () => ({
	AddSshHostDialog: () => null,
	AddRemoteProjectDialog: () => null,
}));
vi.mock("@/components/agents/quickDispatch/QuickDispatchFolderDialog", () => ({
	QuickDispatchFolderDialog: () => null,
}));

import { WorkNewComposer } from "./WorkNewComposer";

const route = testDureBackendRouteAuthority("local", "gen-1", "local");

beforeEach(() => {
	localStorage.clear();
	vi.clearAllMocks();
	fixture.limited = false;
	fixture.offline = false;
	fixture.profile = "local";
	useWorkNewStore.setState({
		open: true,
		attempt: null,
		started: null,
		choices: {
			projectId: null,
			hostId: null,
			provider: "claude",
			accountId: null,
			model: null,
			effort: null,
			permission: "inherit",
			name: "custom-task-name",
			reportsTo: null,
		},
	});
	useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => ({
		body: "Investigate flaky test",
		files: [],
		sending: false,
	}));
	useWorkStartQueueStore.getState().setProfileSnapshot("local", {
		supported: true,
		items: [],
		room: null,
		routeAuthority: route,
	});
});

afterEach(() => {
	cleanup();
	useWorkStartQueueStore.getState().reset();
});

describe("WorkNewComposer Start when there is room", () => {
	it("stays enabled at usage limit, clears draft and custom name, keeps New open, and shows confirmation toast", async () => {
		fixture.limited = true;
		const queue = vi.fn().mockResolvedValue({
			profileId: "local",
			outcome: {
				kind: "queued",
				item: {
					queueId: "queue-1",
					idempotencyKey: "key-1",
					position: 2,
					title: "custom-task-name",
					projectName: null,
					providerId: "claude",
					accountName: null,
					model: null,
					effort: null,
					permissionMode: null,
					notePreview: "Investigate flaky test",
					createdAtMs: 1_000,
					updatedAtMs: 1_000,
					waitReason: null,
					canStartNow: false,
					unreadable: false,
				},
				room: {
					workingAgents: 4,
					maxWorking: 4,
					configuredMaxWorking: null,
					autoMaxWorking: 4,
					loadLevel: "normal",
					memoryLevel: "normal",
				},
				routeAuthority: route,
			},
		});

		render(<WorkNewComposer queue={queue} />);

		// Primary Send is blocked by usage limit (no accountChoice), while queue action stays enabled.
		const sendButton = screen.getByRole("button", {
			name: t("agents.chat.send"),
		}) as HTMLButtonElement;
		expect(
			sendButton.disabled || sendButton.getAttribute("aria-disabled") === "true",
		).toBe(true);

		const queueButton = screen.getByRole("button", {
			name: t("work.new.startWhenRoom"),
		}) as HTMLButtonElement;
		expect(queueButton.disabled).toBe(false);

		fireEvent.click(queueButton);
		await waitFor(() => expect(queue).toHaveBeenCalledTimes(1));

		expect(draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT).body).toBe(
			"",
		);
		expect(useWorkNewStore.getState().choices?.name).toBeNull();
		expect(useWorkNewStore.getState().open).toBe(true);
		expect(fixture.showToast).toHaveBeenCalledWith(
			t("work.queue.toast.queued", { position: 2, title: "custom-task-name" }),
		);
	});

	it("hides Start when there is room when the backend does not support agent_spawn.queue.v1", () => {
		useWorkStartQueueStore.getState().setProfileSnapshot("local", {
			supported: false,
			items: [],
			room: null,
		});
		render(<WorkNewComposer queue={vi.fn()} />);
		expect(
			screen.queryByRole("button", { name: t("work.new.startWhenRoom") }),
		).toBeNull();
	});
});
