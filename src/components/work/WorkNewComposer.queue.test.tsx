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
	queuedLevels: false,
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
				auto: choices.workLevel && { enabled: true, levels: true, queuedLevels: fixture.queuedLevels, levelPick: { levelRevision: 4 } },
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
	fixture.queuedLevels = false;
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
	it("requires queue support for this kind and never starts directly on an enqueue refusal", async () => {
		const workLevel = { kind: "hard", levelRevision: 4, providerId: "claude", executionProfile: { kind: "provider_default" } } as const;
		useWorkNewStore.getState().change({ workLevel, effort: "high", autoProvider: true });
		const launch = vi.fn();
		const queue = vi.fn().mockRejectedValue(new Error("refused"));
		const view = render(<WorkNewComposer launch={launch} queue={queue} />);
		const action = () => screen.queryByRole("button", { name: t("work.new.startWhenRoom") });
		expect(action()).toBeNull();
		fixture.queuedLevels = true;
		view.rerender(<WorkNewComposer launch={launch} queue={queue} />);
		fireEvent.click(action()!);
		await waitFor(() => expect(queue).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ workLevel, effort: "high" })));
		expect(launch).not.toHaveBeenCalled();
		expect(useWorkNewStore.getState().choices?.workLevel).toEqual(workLevel);
		expect(draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT).body).toBe("Investigate flaky test");
	});

	it("queues a single account and effort override and clears both before the next draft", async () => {
		const workLevel = { kind: "hard", levelRevision: 4, providerId: "claude",
			executionProfile: { kind: "credential_reference", reference_id: "home", credential_generation: "first" } } as const;
		fixture.queuedLevels = true;
		useWorkNewStore.getState().change({ workLevel, effort: "high", autoProvider: true, workLevelRoute: route });
		const queue = vi.fn().mockResolvedValue({ profileId: "local", outcome: { kind: "already_started" } });
		render(<WorkNewComposer queue={queue} />);
		fireEvent.click(screen.getByRole("button", { name: t("work.new.startWhenRoom") }));
		await waitFor(() => expect(queue).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
			workLevel, effort: "high", workLevelRoute: route,
		})));
		expect(useWorkNewStore.getState().choices).toMatchObject({ workLevel: undefined, workLevelRoute: undefined, effort: null });
	});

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

	it("blocks Enter/launch and locks editing while queueing so a task cannot start twice or lose edits", async () => {
		let resolveQueue!: (value: unknown) => void;
		const queue = vi.fn(
			() =>
				new Promise((resolve) => {
					resolveQueue = resolve;
				}),
		);
		const launch = vi.fn();

		render(<WorkNewComposer queue={queue as never} launch={launch} />);

		const textarea = screen.getByPlaceholderText(
			t("work.new.placeholder"),
		) as HTMLTextAreaElement;
		const queueButton = screen.getByRole("button", {
			name: t("work.new.startWhenRoom"),
		}) as HTMLButtonElement;

		fireEvent.click(queueButton);
		await waitFor(() => expect(queue).toHaveBeenCalledTimes(1));

		// Composer is locked while queueing, and pressing Enter must NOT trigger launch.
		expect(textarea.readOnly).toBe(true);
		fireEvent.keyDown(textarea, { key: "Enter" });
		fireEvent.change(textarea, { target: { value: "Extra text while queueing" } });
		expect(launch).not.toHaveBeenCalled();
		expect(draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT).body).toBe(
			"Investigate flaky test",
		);

		resolveQueue({
			profileId: "local",
			outcome: {
				kind: "queued",
				item: {
					queueId: "queue-1",
					idempotencyKey: "key-1",
					position: 1,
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
					canStartNow: true,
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
		await waitFor(() =>
			expect(draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT).body).toBe(
				"",
			),
		);
		expect(launch).not.toHaveBeenCalled();
	});

	it("keeps Enter from launching the same task after leaving and reopening New during a queue request", async () => {
		let refuse!: (error: Error) => void;
		const queue = vi.fn(() => new Promise<never>((_, reject) => { refuse = reject; }));
		const launch = vi.fn();
		const composer = <WorkNewComposer queue={queue} launch={launch} />;
		const view = render(composer);
		const queueButton = () => screen.getByRole("button", { name: t("work.new.startWhenRoom") });
		fireEvent.click(queueButton());
		expect(queue).toHaveBeenCalledOnce();

		// Selecting a conversation unmounts New. Opening it again keeps the draft.
		view.unmount();
		const work = useWorkNewStore.getState();
		work.close();
		work.show(work.choices!);
		render(composer);
		const input = screen.getByPlaceholderText(t("work.new.placeholder")) as HTMLTextAreaElement;
		fireEvent.keyDown(input, { key: "Enter" });
		expect(launch).not.toHaveBeenCalled();
		expect(input.readOnly).toBe(true);
		expect(queueButton().getAttribute("aria-busy")).toBe("true");
		expect(document.querySelector('[data-slot="work-new-starting"]')).toBeNull();

		refuse(new Error("Queue full"));
		await waitFor(() => expect(input.readOnly).toBe(false));
		expect(input.value).toBe("Investigate flaky test");
		expect(queueButton().getAttribute("aria-busy")).toBeNull();
	});

	it("reuses the same requestId on a second press after a lost answer, and allocates a fresh key when the draft changes", async () => {
		const queue = vi
			.fn()
			.mockRejectedValueOnce(new Error("transport lost"))
			.mockResolvedValueOnce({
				profileId: "local",
				outcome: {
					kind: "queued",
					item: {
						queueId: "queue-1",
						idempotencyKey: "same-key",
						position: 1,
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
						canStartNow: true,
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
			})
			.mockResolvedValueOnce({
				profileId: "local",
				outcome: {
					kind: "queued",
					item: {
						queueId: "queue-2",
						idempotencyKey: "second-key",
						position: 2,
						title: "Second task",
						projectName: null,
						providerId: "claude",
						accountName: null,
						model: null,
						effort: null,
						permissionMode: null,
						notePreview: "Second task",
						createdAtMs: 2_000,
						updatedAtMs: 2_000,
						waitReason: null,
						canStartNow: true,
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
		const queueButton = screen.getByRole("button", {
			name: t("work.new.startWhenRoom"),
		});

		fireEvent.click(queueButton);
		await waitFor(() => expect(queue).toHaveBeenCalledTimes(1));
		await waitFor(() =>
			expect((queueButton as HTMLButtonElement).disabled).toBe(false),
		);

		// Second press after lost answer with identical draft reuses the exact same requestId.
		fireEvent.click(queueButton);
		await waitFor(() => expect(queue).toHaveBeenCalledTimes(2));
		const firstId = queue.mock.calls[0][0].requestId;
		const secondId = queue.mock.calls[1][0].requestId;
		expect(secondId).toBe(firstId);

		// New draft gets a fresh requestId.
		const textarea = screen.getByPlaceholderText(t("work.new.placeholder"));
		fireEvent.change(textarea, { target: { value: "Second task" } });
		fireEvent.click(queueButton);
		await waitFor(() => expect(queue).toHaveBeenCalledTimes(3));
		expect(queue.mock.calls[2][0].requestId).not.toBe(firstId);
	});
});
