// @vitest-environment jsdom
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { PickDuringCheck } from "./useWorkProviderCheck";
import { NewAgentNotStarted, type StartNewAgent } from "@/lib/work/startNewAgent";
import { keepNewAgentAttempt } from "@/lib/work/newAgentAttempt";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { stubSmallPictureDrawing } from "@/test/smallPictureStub";
import { pastedFile, pastedPicture } from "@/test/webkitPaste";
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChooseAnotherFolder } from "@/lib/spaces/registerBackendProject";
import { WorkNewComposer } from "./WorkNewComposer";
import * as files from "@/lib/files/externalFileDrop";
import { useWorkImportSessionStore } from "@/lib/work/workImportSessionStore";
import {
	ensureRecentSessionHistory,
	resetRecentSessionHistoryForTests,
} from "@/lib/sessions/recentSessionHistoryResource";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import {
	useComposerDrafts,
	draftAt,
	draftPlace,
} from "@/lib/team/composerDrafts";
import { chosenCheckout, newAgentFolder } from "@/lib/work/newAgentCheckout";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";
import { conversationKey } from "@/lib/team/teamModel";
import { t } from "@/lib/i18n";
import { DureAgentRunError } from "@/lib/ipc/dureAgentRun";
import { PROVIDERS, type Provider } from "@/types";

const fixture = vi.hoisted(() => ({
	lead: undefined as unknown,
	limited: false,
	offline: false,
	isRepo: true,
	projects: [] as { id: string; name: string; path: string; kind: "local"; isRepo: boolean }[],
	hosts: [] as { id: string; name: string }[],
	providers: ["claude", "codex", "kimi"] as Provider[],
	installed: [] as Provider[],
	suggested: undefined as Provider | undefined,
	retryProfile: vi.fn(),
	support: undefined as "checking" | "ready" | "older" | "unavailable" | undefined,
	installedDetected: false,
	firstLocalChatNoticeKey: undefined as string | undefined,
	platform: "macos" as "macos" | "windows",
	runInstall: vi.fn(),
	opened: vi.fn(async () => ({})),
	tauri: true,
	openFolderDialog: vi.fn<(...args: unknown[]) => Promise<unknown>>(),
	inspectLocalProject: vi.fn<(...args: unknown[]) => Promise<unknown>>(),
	listConversations: vi.fn<(...args: unknown[]) => Promise<unknown[]>>(
		async () => [],
	),
}));
vi.mock("./useWorkNew", async () => {
	const { useWorkNewStore } = await import("@/lib/work/workNewStore");
	const checkout = await import("@/lib/work/newAgentCheckout");
	return {
		useWorkNew: () => {
			const store = useWorkNewStore();
			const choices = fixture.suggested && store.choices?.autoProvider
				? { ...store.choices, provider: fixture.suggested }
				: store.choices!;
			const project = fixture.projects.find((item) => item.id === choices.projectId);
			return {
				...store,
				auto: fixture.support && {
					retryProfile: fixture.support === "unavailable" ? fixture.retryProfile : undefined,
					checkingProfile: fixture.support === "checking", older: fixture.support === "older",
					pending: fixture.support === "checking", enabled: fixture.support === "ready",
				},
				choices,
				project,
				projects: fixture.projects,
				folder: checkout.newAgentFolder(choices, fixture.projects),
				checkout: checkout.chosenCheckout(choices),
				hosts: fixture.hosts,
				providers: fixture.providers,
				selectedAccount: () => "selected",
				installed: fixture.installed,
				installedDetected: fixture.installedDetected,
				firstLocalChatNoticeKey: fixture.firstLocalChatNoticeKey,
				activeSpaceId: "space-1",
				conversations: { rows: [] },
				lead: fixture.lead,
				limited: fixture.limited,
				offline: fixture.offline,
				isRepo: fixture.isRepo,
				inspectChosenFolder: fixture.inspectLocalProject,
				show: vi.fn(),
			};
		},
	};
});
vi.mock("./useWorkProviderInstall", () => ({
	useWorkProviderInstall: () => fixture.runInstall,
}));
vi.mock("@/lib/workspace/desktop/desktopPlatform", async (original) => ({
	...(await original<typeof import("@/lib/workspace/desktop/desktopPlatform")>()),
	detectDesktopPlatform: () => fixture.platform,
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
	open: (...args: unknown[]) => fixture.openFolderDialog(...args),
}));
vi.mock("@/lib/ipc/core", async (original) => ({
	...(await original<typeof import("@/lib/ipc/core")>()),
	isTauri: () => fixture.tauri,
}));
vi.mock("@/lib/agents/providerConversationDiscovery", () => ({
	listProviderConversations: (...args: unknown[]) =>
		fixture.listConversations(...args),
}));
vi.mock("@/components/ssh/SshHostDialogs", () => ({
	AddSshHostDialog: () => null,
	AddRemoteProjectDialog: () => <div data-testid="remote-folder-dialog" />,
}));
vi.mock("./useNewAgentName", () => ({
	useNewAgentName: (_note: string, _hostId: string | null, edited: string | null) =>
		edited ?? "Look at the cache",
}));
vi.mock("./WorkNewRunLine", () => ({
	WorkNewRunLine: ({
		error,
		checking,
		pickDuringCheck,
		menu,
	}: {
		error?: string;
		checking?: boolean;
		pickDuringCheck?: PickDuringCheck;
		menu?: { open: boolean };
	}) => pickDuringCheck ? <>
		<button type="button" onClick={() => pickDuringCheck("claude")}>Pick provider</button>
		<button type="button" onClick={() => pickDuringCheck("codex", "chosen")}>Pick login</button>
	</> : <span>{menu?.open ? "Menu open" : checking ? t("common.checking") : error}</span>,
}));
vi.mock("./WorkNewRecovery", () => ({
	WorkNewRecovery: ({ cause, failure, onInstalled }: { cause: unknown; failure?: { text: string; details: string }; onInstalled(): void }) => (
		<>
			{cause !== undefined && <p data-testid="cause" />}
			{failure && <p data-testid="failure">{`${failure.text}|${failure.details}`}</p>}
			<button type="button" data-testid="installed" onClick={onInstalled} />
		</>
	),
}));
vi.mock("./useWorkConversations", () => ({ useRowName: () => "Cedar lead" }));
vi.mock("@/lib/work/startNewAgent", () => ({
	startNewAgent: vi.fn(),
	NewAgentNotStarted: class extends Error {},
}));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => ({
		openWith: fixture.opened,
		workspaceOf: () => ({ organization: "mine" }),
	}),
}));
vi.mock("@/components/agents/quickDispatch/QuickDispatchFolderDialog", () => ({
	QuickDispatchFolderDialog: () => (
		<div data-testid="quick-dispatch-folder-dialog" />
	),
}));
vi.mock("@/lib/spaces/projectAdd", () => ({
	inspectLocalProject: (...args: unknown[]) =>
		fixture.inspectLocalProject(...args),
}));

beforeEach(() => {
	localStorage.clear();
	fixture.lead = undefined;
	fixture.limited = false;
	fixture.offline = false;
	fixture.isRepo = true;
	fixture.projects = [];
	fixture.hosts = [];
	fixture.providers = ["claude", "codex", "kimi"];
	fixture.installed = [];
	fixture.support = undefined;
	fixture.suggested = undefined;
	fixture.installedDetected = false;
	fixture.firstLocalChatNoticeKey = undefined;
	fixture.platform = "macos";
	fixture.runInstall.mockReset();
	fixture.opened.mockClear();
	fixture.tauri = true;
	fixture.openFolderDialog.mockReset();
	fixture.inspectLocalProject.mockReset();
	fixture.listConversations.mockReset().mockResolvedValue([]);
	resetRecentSessionHistoryForTests();
	useComposerDrafts.setState({ drafts: new Map() });
	useWorkImportSessionStore.setState({ open: false, initialQuery: "", nonce: 0 });
	useWorkNewStore.setState({
		open: true,
		attempt: null,
		started: null,
		choices: {
			projectId: null,
			hostId: null,
			provider: "codex",
			accountId: null,
			model: null,
			effort: null,
			permission: "inherit",
			name: null,
			reportsTo: null,
		},
	});
});
afterEach(cleanup);
const box = () =>
	screen.getByRole("textbox", { name: t("agents.chat.composerLabel") });
const write = (body: string) =>
	fireEvent.change(box(), { target: { value: body } });
const result = {
	requestId: "request-1",
	agentId: "helper",
	name: "helper",
	profile: "local",
	conversation: "dm-helper",
	seq: 1,
	place: "/agent",
};

describe("New's shared conversation box", () => {
	it("says a failed start in words, for the chosen server, without its code", async () => {
		const failed = Object.assign(new Error("general"), {
			code: "agent_run_stage_failed",
			details: { stage: "structured_launch", errorCode: "claude_conversation_host_attach_failed", providerId: "claude" },
		});
		render(<WorkNewComposer launch={vi.fn(async () => Promise.reject(failed))} />);
		write("Look at the cache");
		await act(async () => {
			fireEvent.submit(box().closest("form")!);
		});
		expect(screen.getByTestId("failure").textContent).toBe(
			`${t("agents.startFailure.chatHere", { provider: "Claude Code" })}|structured_launch\nclaude_conversation_host_attach_failed`,
		);
	});
	it("shows a provider refusal on the chosen server with both codes in details", async () => {
		fixture.hosts = [{ id: "host-1", name: "Build box" }];
		useWorkNewStore.setState(({ choices }) => ({ choices: { ...choices!, hostId: "host-1" } }));
		const code = "agent_spawn_provider_unavailable";
		const reasonCode = "provider_executable_not_executable";
		const failed = new DureAgentRunError(code, "cannot run", { reasonCode });
		render(<WorkNewComposer launch={vi.fn(async () => Promise.reject(failed))} />);
		write("Look at the cache");
		await act(async () => { fireEvent.submit(box().closest("form")!); });
		expect(screen.getByTestId("failure").textContent).toBe(
			`${t("agents.startFailure.programBlockedThere", { host: "Build box" })}|${code}\n${reasonCode}`,
		);
	});

	it("asks again about an Antigravity start on Windows that has no answer yet, and sends no new one", async () => {
		fixture.platform = "windows";
		useWorkNewStore.setState(({ choices }) => ({ choices: { ...choices!, provider: "antigravity" } }));
		const launch = vi.fn<StartNewAgent>().mockRejectedValue(new Error("lost"));
		render(<WorkNewComposer launch={launch} />);
		write("Look at the cache");
		const send = () => act(async () => { fireEvent.submit(box().closest("form")!); });
		await send();
		expect(launch).not.toHaveBeenCalled();
		const attempt = { ...useWorkNewStore.getState().choices!, requestId: "sent-before", body: "Look at the cache", files: [] };
		await act(async () => useWorkNewStore.setState({ attempt }));
		launch.mockClear();
		await send();
		expect(launch).toHaveBeenCalledExactlyOnceWith(attempt);
	});

	it("says what is next once a missing CLI's installer finished, and sends the same words as a new start (#4173)", async () => {
		const refused = new NewAgentNotStarted(new Error("missing"));
		const launch = vi.fn<StartNewAgent>().mockRejectedValueOnce(refused).mockReturnValueOnce(new Promise(() => {}));
		render(<WorkNewComposer launch={launch} />);
		const { provider } = useWorkNewStore.getState().choices!;
		const next = () => screen.queryAllByRole("status").map((line) => line.textContent);
		const line = t("work.new.installerFinished", { provider: PROVIDERS[provider].label });
		const send = () => act(async () => {
			fireEvent.submit(box().closest("form")!);
		});
		write("Look at the cache");
		await send();
		expect(next()).not.toContain(line);
		expect(useWorkNewStore.getState()).toMatchObject({ attempt: null, started: null });
		fireEvent.click(screen.getByTestId("installed"));
		expect(next()).toContain(line);
		await send();
		expect(next()).not.toContain(line);
		const [first, second] = launch.mock.calls.map(([request]) => request);
		expect(second).toEqual({ ...first, requestId: expect.any(String) });
		expect(second.requestId).not.toBe(first.requestId);
	});
	it("doesn't say a CLI is missing for a provider or a server chosen since", async () => {
		const missing = new DureAgentRunError("agent_spawn_provider_preflight_failed", "missing", {
			reasonCode: "provider_executable_unavailable",
		});
		const choices = useWorkNewStore.getState().choices!;
		const choose = (patch: Partial<typeof choices>) =>
			act(async () => useWorkNewStore.setState({ choices: { ...choices, ...patch } }));
		await choose({ provider: "kimi" });
		render(<WorkNewComposer launch={vi.fn(async () => Promise.reject(Object.assign(new NewAgentNotStarted(missing), { cause: missing })))} />);
		write("Look at the cache");
		await act(async () => {
			fireEvent.submit(box().closest("form")!);
		});
		expect(screen.queryByTestId("cause")).not.toBeNull();
		for (const other of [{ provider: "codex" }, { provider: "kimi", hostId: "host-1" }] as const) {
			await choose(other);
			expect(screen.queryByTestId("cause")).toBeNull();
			expect(screen.queryByText(missing.message)).toBeNull();
		}
		await choose({ provider: "kimi" });
		expect(screen.queryByTestId("cause")).not.toBeNull();
	});
	it("doesn't put the last start's code beside a file it can't take", async () => {
		const refused = Object.assign(new Error("a_code"), { code: "a_code" });
		const launch = vi.fn(async () => Promise.reject(Object.assign(new NewAgentNotStarted(refused), { cause: refused })));
		const { container } = render(<WorkNewComposer launch={launch} />);
		write("Look at the cache");
		await act(async () => {
			fireEvent.submit(box().closest("form")!);
		});
		expect(screen.getByTestId("failure").textContent).toContain("a_code");
		const file = new File(["x"], "big.txt");
		Object.defineProperty(file, "size", { value: 1024 ** 3 });
		await act(async () => {
			fireEvent.change(container.querySelector("input[type=file]")!, { target: { files: [file] } });
		});
		await vi.waitFor(() => expect(screen.queryByTestId("failure")).toBeNull());
	});
	it("says the agent is named after the task until somebody gives it another name", () => {
		render(<WorkNewComposer launch={vi.fn(async () => result)} />);
		write("Look at the cache");
		fireEvent.click(screen.getByRole("button", { name: t("work.new.namedAfterTask") }));
		const nameBox = () => screen.getByRole<HTMLInputElement>("textbox", { name: t("work.new.name") });
		expect(nameBox().value).toBe("Look at the cache");
		fireEvent.keyDown(nameBox(), { key: "Enter" });
		fireEvent.click(screen.getByRole("button", { name: t("work.new.namedAfterTask") }));
		fireEvent.change(nameBox(), { target: { value: "Phone messages" } });
		fireEvent.keyDown(nameBox(), { key: "Enter" });
		expect(screen.getByRole("button", { name: t("work.new.named", { name: "Phone messages" }) })).toBeTruthy();
	});
	it("explains Claude’s checkout and sends only the cloud destination", async () => {
		const choices = useWorkNewStore.getState().choices!;
		useWorkNewStore.setState({
			choices: { ...choices, provider: "claude", cloud: { kind: "cloud" }, folderPath: "/repo" },
		});
		const launch = vi.fn<StartNewAgent>(() => new Promise(() => {}));
		render(<WorkNewComposer launch={launch} />);
		expect(screen.getByText(t("work.cloud.claudeReview"))).toBeTruthy();
		write("Test and push a fix");
		await act(async () => {
			fireEvent.submit(box().closest("form")!);
		});
		expect(launch).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
			// The backend tells a person's start from an agent's order by this
			// form (`made_by_new` in agent_start.rs).
			requestId: expect.stringMatching(/^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/),
			provider: "claude", cloud: { kind: "cloud" }, folderPath: "/repo", files: [],
		}));
	});
	it.each([true, false])("sends a kept place only while the folder is a repository (%s)", async (isRepo) => {
		fixture.isRepo = isRepo;
		const checkouts = { "\n/work/cedar": { kind: "new", baseBranch: "dev" } } as const;
		useWorkNewStore.getState().change({ folderPath: "/work/cedar", checkouts });
		const launch = vi.fn<StartNewAgent>(() => new Promise(() => {}));
		render(<WorkNewComposer launch={launch} />);
		write("Look at the cache");
		await act(async () => {
			fireEvent.submit(box().closest("form")!);
		});
		expect(launch.mock.calls[0]![0].checkouts).toEqual(isRepo ? checkouts : undefined);
	});
	it("puts the cursor back in the existing note when Open New is requested, without sending or replacing it", () => {
		const launch = vi.fn(async () => result);
		render(
			<>
				<button type="button">Another view</button>
				<WorkNewComposer onCancel={() => {}} launch={launch} />
			</>,
		);
		write("Keep this note while I look elsewhere.");
		screen.getByRole("button", { name: "Another view" }).focus();
		act(() =>
			useWorkNewStore.getState().show(useWorkNewStore.getState().choices!),
		);
		expect(document.activeElement).toBe(box());
		expect((box() as HTMLTextAreaElement).value).toBe(
			"Keep this note while I look elsewhere.",
		);
		expect(launch).not.toHaveBeenCalled();
	});
	it("restores an unsettled draft after a window reload and checks before any new send", async () => {
		const request = {
			...useWorkNewStore.getState().choices!,
			requestId: "kept-key",
			body: "Words from before the reload",
			files: [],
		};
		await keepNewAgentAttempt({
			schemaVersion: 1,
			request,
			uncertain: true,
			prepared: {
				route: testDureBackendRouteAuthority("backend-one", "generation-one"),
				body: {
					schemaVersion: 1,
					idempotencyKey: request.requestId,
					note: request.body,
					attachments: [],
					place: { kind: "no_project" },
					providerId: request.provider,
				},
			},
		});
		const launch = vi.fn<StartNewAgent>(() => new Promise(() => {}));
		await act(async () => {
			render(<WorkNewComposer launch={launch} />);
		});
		expect(launch).toHaveBeenCalledOnce();
		expect(launch).toHaveBeenCalledWith({ ...request, checkOnly: true });
		expect((box() as HTMLTextAreaElement).value).toBe(request.body);
		expect(box().hasAttribute("readonly")).toBe(true);
		expect(screen.getByText(t("common.checking"))).toBeTruthy();
	});
	it("puts an injected recipient control inside the shared composer", () => {
		render(
			<WorkNewComposer to={<button type="button">Recipient menu</button>} />,
		);
		const recipient = screen.getByRole("button", { name: "Recipient menu" });
		expect(recipient.closest("form")?.getAttribute("data-slot")).toBe(
			"chat-composer",
		);
		expect(screen.queryByText(t("work.new.agent"))).toBeNull();
		expect(
			screen.getByRole("button", { name: t("work.new.noProject") }),
		).toBeTruthy();
	});
	it("warns before sending a registered pick even if the backend cannot suggest another", () => {
		fixture.limited = true;
		useWorkNewStore.getState().change({ accountId: "work" });
		const launch = vi.fn<StartNewAgent>(() => new Promise(() => {}));
		render(<WorkNewComposer launch={launch} />);
		write("Keep my account");
		expect(screen.getByText(t("work.new.limit"))).toBeTruthy();
		fireEvent.keyDown(box(), { key: "Enter" });
		expect(launch.mock.calls[0]?.[0]).toMatchObject({ accountId: "work", accountChoice: "fixed" });
	});

	it.each(["limited", "offline"] as const)(
		"keeps the draft and sends nothing when %s",
		(reason) => {
			fixture[reason] = true;
			const launch = vi.fn<StartNewAgent>();
			render(<WorkNewComposer launch={launch} />);
			write("Keep this draft");
			fireEvent.keyDown(box(), { key: "Enter" });
			expect(launch).not.toHaveBeenCalled();
			expect(draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT).body).toBe(
				"Keep this draft",
			);
			expect(useWorkNewStore.getState().open).toBe(true);
		},
	);
	it("starts nothing on open and admits Enter only once while sending", async () => {
		let finish!: (value: typeof result) => void;
		const launch = vi.fn<StartNewAgent>(
			() =>
				new Promise<typeof result>((resolve) => {
					finish = resolve;
				}),
		);
		render(<WorkNewComposer launch={launch} />);
		expect(launch).not.toHaveBeenCalled();
		write("Review this note");
		fireEvent.keyDown(box(), { key: "Enter" });
		fireEvent.keyDown(box(), { key: "Enter" });
		expect(launch).toHaveBeenCalledTimes(1);
		expect(launch.mock.calls[0]?.[0]).toMatchObject({
			body: "Review this note",
			projectId: null,
			reportsTo: null,
		});
		await act(async () => finish(result));
		expect(draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT).body).toBe(
			"",
		);
		expect(fixture.opened).not.toHaveBeenCalled();
		expect(launch.mock.calls[0]?.[0].name).toBeNull();
	});
	it("says why nothing has started while the folder question waits (#3460)", () => {
		render(<WorkNewComposer launch={vi.fn<StartNewAgent>()} />);
		expect(screen.queryByText(t("work.new.folderWaits"))).toBeNull();
		act(() => useWorkNewStore.setState({ folderWaits: true }));
		expect(screen.getByRole("status").textContent).toBe(t("work.new.folderWaits"));
		act(() => useWorkNewStore.setState({ folderWaits: false }));
		expect(screen.queryByText(t("work.new.folderWaits"))).toBeNull();
	});
	it("does not send Shift+Enter or either form of IME confirmation", () => {
		const launch = vi.fn<StartNewAgent>();
		render(<WorkNewComposer launch={launch} />);
		write("한글 note");
		fireEvent.keyDown(box(), { key: "Enter", shiftKey: true });
		fireEvent.keyDown(box(), { key: "Enter", isComposing: true });
		fireEvent.keyDown(box(), { key: "Enter", keyCode: 229 });
		expect(launch).not.toHaveBeenCalled();
	});
	it("closes a place picker before Escape can cancel the box", async () => {
		const onCancel = vi.fn();
		render(<WorkNewComposer onCancel={onCancel} />);
		fireEvent.keyDown(
			screen.getByRole("button", { name: t("work.new.noProject") }),
			{ key: "Enter" },
		);
		const menu = await screen.findByRole("menu");
		fireEvent.keyDown(menu, { key: "Escape" });
		expect(screen.queryByRole("menu")).toBeNull();
		expect(onCancel).not.toHaveBeenCalled();
		fireEvent.keyDown(box(), { key: "Escape" });
		expect(onCancel).toHaveBeenCalledOnce();
	});
	it("keeps the same request and note through an uncertain send and a remount", async () => {
		const launch = vi.fn<StartNewAgent>(async () => {
			throw new Error("Offline");
		});
		const view = render(<WorkNewComposer launch={launch} />);
		write("Keep these words");
		await act(async () => fireEvent.keyDown(box(), { key: "Enter" }));
		const original = launch.mock.calls[0]?.[0];
		expect(box().hasAttribute("readonly")).toBe(true);
		for (const label of ["work.new.chooseFolder", "work.new.useServer"])
			expect(
				screen.getByRole("button", { name: t(label) }).hasAttribute("disabled"),
			).toBe(true);
		view.unmount();
		await act(async () => {
			render(<WorkNewComposer launch={launch} />);
		});
		expect(launch.mock.calls[1]?.[0]).toEqual({ ...original, checkOnly: true });
		await act(async () => fireEvent.keyDown(box(), { key: "Enter" }));
		expect(launch.mock.calls[2]?.[0]).toEqual(original);
		act(() => {
			useComposerDrafts
				.getState()
				.change(NEW_AGENT_DRAFT, () => ({ body: "A later draft mutation" }));
		});
		expect((box() as HTMLTextAreaElement).value).toBe("Keep these words");
		expect(draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT).body).toBe(
			"A later draft mutation",
		);
	});
	it("appends the note and files to a lead's existing draft and sends nothing", () => {
		const destination = draftPlace(conversationKey("mine", "dm-lead"));
		fixture.lead = {
			key: "local\nlead",
			direct: { conversation: "dm-lead", source: { profile: "local" } },
		};
		const file = {
			fileName: "note.txt",
			dataB64: "YQ==",
			bytes: 1,
			mediaType: "text/plain",
		};
		useComposerDrafts
			.getState()
			.change(destination, () => ({ body: "Existing words" }));
		useComposerDrafts
			.getState()
			.change(NEW_AGENT_DRAFT, () => ({ body: "New words", files: [file] }));
		const launch = vi.fn<StartNewAgent>();
		render(<WorkNewComposer launch={launch} />);
		fireEvent.click(
			screen.getByRole("button", {
				name: t("work.new.writeToLead", { name: "Cedar lead" }),
			}),
		);
		expect(draftAt(useComposerDrafts.getState(), destination)).toMatchObject({
			body: "Existing words\n\nNew words",
			files: [file],
			sending: false,
		});
		expect(
			draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT).files,
		).toEqual([]);
		expect(launch).not.toHaveBeenCalled();
		expect(fixture.opened).not.toHaveBeenCalled();
	});
});

it("shows the greeting for each empty draft and leaves the composer focused", () => {
	render(<WorkNewComposer />);
	expect(screen.getByText(t("work.new.greeting"))).toBeTruthy();
	expect(document.activeElement).toBe(box());
	write("Find why the tests are slow.");
	expect(screen.queryByText(t("work.new.greeting"))).toBeNull();
	write("");
	expect(screen.getByText(t("work.new.greeting"))).toBeTruthy();
	expect(document.activeElement).toBe(box());
	act(() =>
		useComposerDrafts
			.getState()
			.change(NEW_AGENT_DRAFT, () => ({
				files: [
					{
						fileName: "test.txt",
						mediaType: "text/plain",
						bytes: 1,
						dataB64: "YQ==",
					},
				],
			})),
	);
	expect(screen.queryByText(t("work.new.greeting"))).toBeNull();
});

it.each(["now", "attachment", "changed host", "terminal", "permission"])("keeps a refused draft and its explicit login while submitting (%s)", async (scenario) => {
	useWorkNewStore.setState(({ choices }) => ({ choices: { ...choices!, autoProvider: true } }));
	const profile = { kind: "credential_reference", reference_id: "one", credential_generation: "g1" };
	const cause = new DureAgentRunError("agent_spawn_no_provider_room", "opaque", {
		logins: [
			{ providerId: "codex", accountName: "Full", executionProfile: { kind: "provider_default" }, reason: "limit",
				limit: { window: "weekly", resetsAtMs: Date.now() + 3_600_000 } },
			{ providerId: "claude", accountName: "One", executionProfile: profile, reason: "unknown" },
			{ providerId: "codex", accountName: "Two", executionProfile: { kind: "provider_default" }, reason: "paid" },
		],
	});
	const refusal = Object.assign(new NewAgentNotStarted(cause), { cause });
	const launch = vi.fn().mockRejectedValueOnce(refusal).mockResolvedValueOnce(result);
	const { container } = render(<WorkNewComposer launch={launch} />);
	write("Review the draft");
	await act(async () => { fireEvent.submit(box().closest("form")!); });
	await screen.findByText(t("work.new.providerNoRoom"));
	expect((box() as HTMLTextAreaElement).value).toBe("Review the draft");
	const action = (account: string) => t("work.new.providerStart", { account });
	expect(screen.queryByRole("button", { name: action("Full") })).toBeNull();
	expect(screen.getByRole("button", { name: action("Two") })).toBeTruthy();
	if (scenario === "terminal" || scenario === "permission") {
		act(() => useWorkNewStore.getState().change(scenario === "terminal"
			? { interactionPreference: "native_cli" } : { permission: "auto_edit" }));
		expect(screen.queryByRole("button", { name: action("One") })).toBeNull();
		expect((box() as HTMLTextAreaElement).value).toBe("Review the draft");
		expect(launch).toHaveBeenCalledTimes(1);
		return;
	}
	let resolve!: (payloads: files.DroppedFilePayload[]) => void;
	const pending = new Promise<files.DroppedFilePayload[]>((done) => { resolve = done; });
	if (scenario !== "now") {
		vi.spyOn(files, "prepareDroppedFilePayloads").mockReturnValueOnce(pending);
		const file = new File(["a"], "test.txt", { type: "text/plain" });
		fireEvent.change(container.querySelector("input[type=file]")!, { target: { files: [file] } });
	}
	await act(async () => { fireEvent.click(screen.getByRole("button", { name: action("One") })); });
	if (scenario !== "now") {
		expect(launch).toHaveBeenCalledTimes(1);
		if (scenario === "changed host") act(() => useWorkNewStore.getState().change({ hostId: "other" }));
		await act(async () => resolve([{ fileName: "test.txt", dataB64: "YQ==" }]));
		vi.restoreAllMocks();
		if (scenario === "changed host") {
			expect(launch).toHaveBeenCalledTimes(1);
			expect(screen.queryByText(t("work.new.providerNoRoom"))).toBeNull();
			return;
		}
		expect(launch.mock.calls[1][0].files).toHaveLength(1);
	}
	expect(launch).toHaveBeenCalledTimes(2);
	expect(launch.mock.calls[1][0]).toMatchObject({ provider: "claude", accountId: "one",
		manualLogin: profile, autoProvider: false, permission: "require_approvals",
		body: "Review the draft", accountChoice: "fixed" });
	expect(launch.mock.calls[0][0].requestId).not.toBe(launch.mock.calls[1][0].requestId);
});

it("opens Work's past CLI session importer from the empty-list History shortcut (#4620)", () => {
	render(<WorkNewComposer />);
	expect(useWorkImportSessionStore.getState().open).toBe(false);
	fireEvent.click(screen.getByRole("button", { name: t("work.new.history") }));
	expect(useWorkImportSessionStore.getState().open).toBe(true);
});

describe("N1: launch progress feedback and send button tooltip", () => {
	it("shows inline starting status, spinner button, and never shows Try again while actively launching", async () => {
		let fail!: (error: Error) => void;
		const launch = vi.fn<StartNewAgent>(
			() =>
				new Promise((_, reject) => {
					fail = reject;
				}),
		);
		render(<WorkNewComposer launch={launch} />);
		write("Investigate flaky test");
		fireEvent.submit(box().closest("form")!);

		const status = document.querySelector('[data-slot="work-new-starting"]');
		expect(status).not.toBeNull();
		expect(status?.textContent).toContain(
			t("agents.quickDispatch.progress.starting"),
		);
		expect(status?.querySelector(".dure-loader")).not.toBeNull();

		const sendButton = screen.getByRole("button", {
			name: t("agents.quickDispatch.progress.starting"),
		});
		expect(sendButton.getAttribute("aria-busy")).toBe("true");
		expect(sendButton.getAttribute("title")).not.toBe(t("common.retry"));
		expect(
			screen.queryByRole("button", { name: t("common.retry") }),
		).toBeNull();

		await act(async () => fail(new Error("Offline")));
		expect(document.querySelector('[data-slot="work-new-starting"]')).toBeNull();
		const retryButton = screen.getByRole("button", {
			name: t("common.retry"),
		});
		expect(retryButton.getAttribute("aria-busy")).toBeNull();
	});

	it("shows the first Claude chat download notice when useWorkNew reports one", () => {
		fixture.firstLocalChatNoticeKey =
			"agents.quickDispatch.progress.firstClaudeChat";
		useWorkNewStore.getState().change({ provider: "claude", hostId: null });
		render(<WorkNewComposer launch={vi.fn<StartNewAgent>(() => new Promise(() => {}))} />);
		write("Draft a design doc");
		fireEvent.submit(box().closest("form")!);

		const status = document.querySelector('[data-slot="work-new-starting"]');
		expect(status?.textContent).toContain(
			t("agents.quickDispatch.progress.firstClaudeChat"),
		);
	});

	it("omits the first Claude chat notice when none applies", () => {
		fixture.firstLocalChatNoticeKey = undefined;
		useWorkNewStore.getState().change({ provider: "claude", hostId: null });
		render(<WorkNewComposer launch={vi.fn<StartNewAgent>(() => new Promise(() => {}))} />);
		write("Draft a design doc");
		fireEvent.submit(box().closest("form")!);

		const status = document.querySelector('[data-slot="work-new-starting"]');
		expect(status?.textContent).toContain(
			t("agents.quickDispatch.progress.starting"),
		);
		expect(status?.textContent).not.toContain(
			t("agents.quickDispatch.progress.firstClaudeChat"),
		);
	});
});

describe("N4: pre-send missing-CLI setup banner", () => {
	it("never flashes before local provider detection resolves", () => {
		fixture.installedDetected = false;
		fixture.installed = [];
		render(<WorkNewComposer />);
		expect(
			document.querySelector('[data-slot="work-new-missing-provider"]'),
		).toBeNull();
	});

	it("renders a calm inline banner with 1-click install and installed provider switch", () => {
		fixture.installedDetected = true;
		fixture.installed = ["claude"];
		useWorkNewStore.getState().change({ provider: "codex", hostId: null });
		render(<WorkNewComposer />);

		const banner = document.querySelector(
			'[data-slot="work-new-missing-provider"]',
		);
		expect(banner).not.toBeNull();
		expect(banner?.textContent).toContain(
			t("work.new.providerNotInstalled", { provider: PROVIDERS.codex.label }),
		);

		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.install.action", { provider: PROVIDERS.codex.label }),
			}),
		);
		expect(fixture.runInstall).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({ provider: "codex" }),
			expect.objectContaining({ onComplete: expect.any(Function) }),
		);

		fireEvent.click(
			screen.getByRole("button", {
				name: t("work.new.useProvider", { provider: PROVIDERS.claude.label }),
			}),
		);
		expect(useWorkNewStore.getState().choices?.provider).toBe("claude");
	});

	it("never fires for a remote SSH host or cloud destination", () => {
		fixture.installedDetected = true;
		fixture.installed = [];
		fixture.hosts = [{ id: "host-1", name: "Build box" }];
		useWorkNewStore.getState().change({ provider: "codex", hostId: "host-1" });
		const view = render(<WorkNewComposer />);
		expect(
			document.querySelector('[data-slot="work-new-missing-provider"]'),
		).toBeNull();

		act(() =>
			useWorkNewStore
				.getState()
				.change({ provider: "claude", hostId: null, cloud: { kind: "cloud" } }),
		);
		view.rerender(<WorkNewComposer />);
		expect(
			document.querySelector('[data-slot="work-new-missing-provider"]'),
		).toBeNull();
	});
});

describe("N12: pre-launch isolated worktree cue", () => {
	it("shows a calm inline worktree cue when a Git repository uses the default new worktree mode", () => {
		fixture.projects = [
			{ id: "cedar", name: "cedar", path: "/work/cedar", kind: "local", isRepo: true },
		];
		fixture.isRepo = true;
		useWorkNewStore.getState().change({ projectId: "cedar" });
		render(<WorkNewComposer />);
		const cue = document.querySelector('[data-slot="work-new-worktree-cue"]');
		expect(cue?.textContent).toContain(t("work.new.isolatedWorktreeCue"));
		expect(chosenCheckout(useWorkNewStore.getState().choices!)).toEqual({ kind: "new" });
		expect(
			newAgentFolder(useWorkNewStore.getState().choices!, fixture.projects)?.path,
		).toBe("/work/cedar");
	});

	it("hides the worktree cue for no project, non-repositories, own checkout, existing worktree, or cloud", () => {
		fixture.projects = [
			{ id: "cedar", name: "cedar", path: "/work/cedar", kind: "local", isRepo: true },
		];
		// No project selected
		const view = render(<WorkNewComposer />);
		expect(document.querySelector('[data-slot="work-new-worktree-cue"]')).toBeNull();

		// Non-repository folder
		fixture.isRepo = false;
		act(() => useWorkNewStore.getState().change({ folderPath: "/tmp/notes", folderIsRepo: false }));
		view.rerender(<WorkNewComposer />);
		expect(document.querySelector('[data-slot="work-new-worktree-cue"]')).toBeNull();

		// Project's own checkout
		fixture.isRepo = true;
		act(() =>
			useWorkNewStore.getState().change({
				projectId: "cedar",
				folderPath: undefined,
				checkouts: { cedar: { kind: "own" } },
			}),
		);
		view.rerender(<WorkNewComposer />);
		expect(document.querySelector('[data-slot="work-new-worktree-cue"]')).toBeNull();

		// Existing worktree
		act(() =>
			useWorkNewStore.getState().change({
				checkouts: { cedar: { kind: "existing", path: "/work/cedar/.worktrees/a", branch: "agent/a" } },
			}),
		);
		view.rerender(<WorkNewComposer />);
		expect(document.querySelector('[data-slot="work-new-worktree-cue"]')).toBeNull();

		// Cloud destination
		act(() =>
			useWorkNewStore.getState().change({
				provider: "claude",
				cloud: { kind: "cloud" },
				checkouts: { cedar: { kind: "new" } },
			}),
		);
		view.rerender(<WorkNewComposer />);
		expect(document.querySelector('[data-slot="work-new-worktree-cue"]')).toBeNull();
	});
});

describe("N10: direct local folder picker and smart empty-list History shortcut", () => {
	it("invokes the native OS folder picker directly on desktop for local Choose folder…", async () => {
		fixture.tauri = true;
		fixture.openFolderDialog.mockResolvedValue("/work/cedar");
		fixture.inspectLocalProject.mockResolvedValue({
			id: "proj-1",
			name: "cedar",
			path: "/work/cedar",
			kind: "local",
			isRepo: true,
		});
		render(<WorkNewComposer />);

		await act(async () => {
			fireEvent.click(
				screen.getByRole("button", { name: t("work.new.chooseFolder") }),
			);
		});

		expect(fixture.openFolderDialog).toHaveBeenCalledExactlyOnceWith({
			directory: true,
			multiple: false,
			defaultPath: undefined,
			title: t("common.chooseWorkingFolder"),
		});
		expect(fixture.inspectLocalProject).toHaveBeenCalledExactlyOnceWith(
			"/work/cedar",
		);
		expect(screen.queryByTestId("quick-dispatch-folder-dialog")).toBeNull();
		expect(useWorkNewStore.getState().choices).toMatchObject({
			projectId: null,
			folderPath: "/work/cedar",
			folderIsRepo: true,
		});
		expect(document.activeElement).toBe(box());
	});

	it("opens the picker again, without an error, after \"Choose another folder\"", async () => {
		fixture.tauri = true;
		fixture.openFolderDialog.mockResolvedValueOnce("D:\\shared").mockResolvedValueOnce("D:\\own");
		fixture.inspectLocalProject
			.mockRejectedValueOnce(new ChooseAnotherFolder())
			.mockImplementationOnce(async (path) => ({ id: "own", name: "own", path, kind: "local", isRepo: false }));
		render(<WorkNewComposer />);

		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("work.new.chooseFolder") }));
		});

		expect(fixture.inspectLocalProject.mock.calls).toEqual([["D:\\shared"], ["D:\\own"]]);
		expect(useWorkNewStore.getState().choices).toMatchObject({ folderPath: "D:\\own", folderIsRepo: false });
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it("returns focus without changing folder when native folder picker is cancelled", async () => {
		fixture.tauri = true;
		fixture.openFolderDialog.mockResolvedValue(null);
		render(<WorkNewComposer />);

		await act(async () => {
			fireEvent.click(
				screen.getByRole("button", { name: t("work.new.chooseFolder") }),
			);
		});

		expect(fixture.inspectLocalProject).not.toHaveBeenCalled();
		expect(useWorkNewStore.getState().choices?.folderPath).toBeUndefined();
		expect(document.activeElement).toBe(box());
	});

	it("falls back to QuickDispatchFolderDialog when native folder picker is unavailable", () => {
		fixture.tauri = false;
		render(<WorkNewComposer />);

		fireEvent.click(
			screen.getByRole("button", { name: t("work.new.chooseFolder") }),
		);

		expect(fixture.openFolderDialog).not.toHaveBeenCalled();
		expect(screen.getByTestId("quick-dispatch-folder-dialog")).toBeTruthy();
	});

	it("opens the remote folder browser instead of the local OS picker for SSH hosts", () => {
		fixture.tauri = true;
		fixture.hosts = [{ id: "host-1", name: "Build box" }];
		useWorkNewStore.getState().change({ hostId: "host-1" });
		render(<WorkNewComposer />);

		fireEvent.click(
			screen.getByRole("button", { name: t("work.new.chooseFolder") }),
		);

		expect(fixture.openFolderDialog).not.toHaveBeenCalled();
		expect(screen.getByTestId("remote-folder-dialog")).toBeTruthy();
	});

	it("hides the empty-list History shortcut once past CLI sessions are known to be empty, without scanning on mount", async () => {
		const view = render(<WorkNewComposer />);
		expect(fixture.listConversations).not.toHaveBeenCalled();
		expect(
			screen.getByRole("button", { name: t("work.new.history") }),
		).toBeTruthy();

		// When history has been checked and 0 past CLI sessions exist, hide History.
		fixture.listConversations.mockResolvedValueOnce([]);
		await act(async () => {
			await ensureRecentSessionHistory([]);
		});
		expect(
			screen.queryByRole("button", { name: t("work.new.history") }),
		).toBeNull();

		// When a subsequent check finds past CLI sessions, show History again.
		resetRecentSessionHistoryForTests();
		fixture.listConversations.mockResolvedValueOnce([
			{
				provider: "claude",
				sessionId: "sess-1",
				cwd: "/work/cedar",
				updatedAt: 1_000,
			},
		]);
		view.rerender(<WorkNewComposer />);
		await act(async () => {
			await ensureRecentSessionHistory([]);
		});
		expect(
			screen.getByRole("button", { name: t("work.new.history") }),
		).toBeTruthy();
	});

	it("renders small image thumbnails for pasted images while non-images stay filename chips", async () => {
		const stub = stubSmallPictureDrawing();
		try {
			render(<WorkNewComposer />);
			const textbox = box();
			fireEvent.paste(textbox, pastedPicture());
			fireEvent.drop(textbox, {
				dataTransfer: {
					types: ["Files"],
					files: [pastedFile("readme.txt", "text/plain", [0x68, 0x69])],
				},
			});

			const picture = await screen.findByRole("img", { name: "image.png" });
			const pictureSlot = picture.closest('[data-slot="attachment-picture"]');
			expect(pictureSlot).not.toBeNull();
			expect(picture.getAttribute("title")).toBe("image.png");
			expect(
				document.querySelectorAll('[data-slot="attachment-chip"]'),
			).toHaveLength(1);
			expect(screen.getByText("readme.txt")).toBeTruthy();

			fireEvent.click(
				within(pictureSlot as HTMLElement).getByRole("button", {
					name: t("agents.chat.attachmentRemove"),
				}),
			);
			expect(screen.queryByRole("img", { name: "image.png" })).toBeNull();
			expect(screen.getByText("readme.txt")).toBeTruthy();
		} finally {
			stub.restore();
		}
	});
});

it.each(["provider", "login"])("keeps one pending Send and accepts a manual %s during checking", async (what) => {
	useWorkNewStore.setState(({ choices }) => ({ choices: { ...choices!, autoProvider: true } }));
	const launch = vi.fn<StartNewAgent>().mockImplementationOnce(async (_, check) => {
		check!.checking(true);
		return new Promise((_, reject) => check!.signal.addEventListener("abort", () => {
			check!.checking(false);
			reject(Object.assign(new NewAgentNotStarted(check!.signal.reason), { cause: check!.signal.reason }));
		}));
	}).mockResolvedValueOnce(result);
	render(<WorkNewComposer launch={launch} />);
	write("Review the draft");
	await act(async () => { fireEvent.submit(box().closest("form")!); });
	expect(box()).toHaveProperty("value", "Review the draft");
	await act(async () => { fireEvent.submit(box().closest("form")!); });
	expect(launch).toHaveBeenCalledOnce();
	await act(async () => { fireEvent.click(screen.getByText(`Pick ${what}`)); });
	expect(launch).toHaveBeenCalledTimes(2);
	expect(launch.mock.calls[1][0]).toMatchObject({
		provider: what === "provider" ? "claude" : "codex", autoProvider: false,
		accountId: what === "provider" ? "selected" : "chosen",
		accountChoice: what === "provider" ? "app_selected" : "fixed",
		body: "Review the draft", permission: "require_approvals",
	});
});

it("keeps a Send waiting for a file when only the suggested provider changes", async () => {
	useWorkNewStore.setState(({ choices }) => ({ choices: { ...choices!, autoProvider: true } }));
	let resolve!: (payloads: files.DroppedFilePayload[]) => void;
	vi.spyOn(files, "prepareDroppedFilePayloads").mockReturnValueOnce(new Promise((done) => { resolve = done; }));
	const launch = vi.fn<StartNewAgent>().mockResolvedValue(result);
	const view = render(<WorkNewComposer launch={launch} />);
	write("With a file");
	fireEvent.change(view.container.querySelector("input[type=file]")!, {
		target: { files: [new File(["a"], "test.txt", { type: "text/plain" })] },
	});
	await act(async () => { fireEvent.submit(box().closest("form")!); });
	expect(launch).not.toHaveBeenCalled();
	fixture.suggested = "claude";
	view.rerender(<WorkNewComposer launch={launch} />);
	await act(async () => resolve([{ fileName: "test.txt", dataB64: "YQ==" }]));
	vi.restoreAllMocks();
	expect(launch).toHaveBeenCalledOnce();
	expect(launch.mock.calls[0][0]).toMatchObject({ autoProvider: true, files: [{ fileName: "test.txt" }] });
});

it("keeps a manual pick, restored file and correct installer through a definite Auto refusal", async () => {
	useWorkNewStore.setState(({ choices }) => ({ choices: { ...choices!, autoProvider: true } }));
	const cause = new DureBackendRequestError("agent_spawn_no_provider_room", "No room",
		{ kind: "operation", disposition: "terminal" });
	const missing = new DureAgentRunError("agent_spawn_provider_preflight_failed", "missing", {
		reasonCode: "provider_executable_unavailable",
	});
	const launch = vi.fn<StartNewAgent>().mockImplementationOnce(async (request, check) => {
		check!.checking(true);
		await new Promise<void>((resolve) => check!.signal.addEventListener("abort", () => resolve()));
		check!.checking(false);
		const draft = { ...request, files: [{ fileName: "test.txt", dataB64: "YQ==", mediaType: "text/plain", bytes: 1 }] };
		throw Object.assign(new NewAgentNotStarted(cause), { cause, draft });
	}).mockRejectedValueOnce(Object.assign(new NewAgentNotStarted(missing), { cause: missing }));
	render(<WorkNewComposer launch={launch} />);
	write("Review the draft");
	await act(async () => { fireEvent.submit(box().closest("form")!); });
	await act(async () => { fireEvent.click(screen.getByText("Pick provider")); });
	expect(launch).toHaveBeenCalledTimes(2);
	expect(launch.mock.calls[1][0]).toMatchObject({ provider: "claude", files: [{ dataB64: "YQ==" }] });
	expect(useWorkNewStore.getState().choices).toMatchObject({ provider: "claude", autoProvider: false });
	expect(screen.queryByTestId("cause")).not.toBeNull();
	expect(draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT).files[0]?.dataB64).toBe("YQ==");
});

it("drops a pending manual pick if New closes before preparation releases the draft", async () => {
	useWorkNewStore.setState(({ choices }) => ({ choices: { ...choices!, autoProvider: true } }));
	let release!: () => void;
	const launch = vi.fn<StartNewAgent>().mockImplementationOnce(async (_, check) => {
		check!.checking(true);
		await new Promise<void>((resolve) => { release = resolve; });
		check!.checking(false);
		throw Object.assign(new NewAgentNotStarted(check!.signal.reason), { cause: check!.signal.reason });
	}).mockResolvedValueOnce(result);
	const view = render(<WorkNewComposer launch={launch} />);
	write("Review the draft");
	await act(async () => { fireEvent.submit(box().closest("form")!); });
	fireEvent.click(screen.getByText("Pick login"));
	expect(launch.mock.calls[0][1]?.signal.aborted).toBe(true);
	view.unmount();
	await act(async () => { release(); });
	expect(launch).toHaveBeenCalledOnce();
	expect(draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT).body).toBe("Review the draft");
});

it("retains the draft after two checking replies and waits for a deliberate retry", async () => {
	useWorkNewStore.setState(({ choices }) => ({ choices: { ...choices!, autoProvider: true } }));
	const cause = new DureBackendRequestError("agent_spawn_provider_checking", "checking",
		{ kind: "operation", disposition: "retry_same" });
	const launch = vi.fn().mockRejectedValueOnce(Object.assign(new NewAgentNotStarted(cause), { cause }))
		.mockResolvedValueOnce(result);
	render(<WorkNewComposer launch={launch} />);
	write("Review the draft");
	await act(async () => { fireEvent.submit(box().closest("form")!); });
	expect(screen.getByText(t("work.new.checksIncomplete"))).toBeTruthy();
	expect(screen.queryByTestId("failure")).toBeNull();
	expect(box()).toHaveProperty("value", "Review the draft");
	fireEvent.click(screen.getByText(t("work.new.runSettings")));
	expect(screen.getByText("Menu open")).toBeTruthy();
	expect(launch).toHaveBeenCalledOnce();
	await act(async () => { fireEvent.click(screen.getByText(t("common.retry"))); });
	expect(launch).toHaveBeenCalledTimes(2);
});

it.each(["ready", "older", "unavailable", "cancel", "changed", "manual"])(
	"keeps one deliberate Send until the local profile answers (%s)", async (scenario) => {
		fixture.support = "checking";
		useWorkNewStore.setState(({ choices }) => ({ choices: { ...choices!, autoProvider: true } }));
		const launch = vi.fn<StartNewAgent>().mockResolvedValue(result);
		const view = render(<WorkNewComposer launch={launch} />);
		write("First task");
		await act(async () => {
			fireEvent.submit(box().closest("form")!);
			fireEvent.submit(box().closest("form")!);
		});
		expect(launch).not.toHaveBeenCalled();
		expect(box()).toHaveProperty("value", "First task");
		expect(box()).toHaveProperty("readOnly", true);
		if (scenario === "manual") {
			await act(async () => { fireEvent.click(screen.getByText("Pick provider")); });
			expect(launch).toHaveBeenCalledOnce();
			expect(launch.mock.calls[0][0]).toMatchObject({
				provider: "claude", autoProvider: false, permission: "require_approvals", body: "First task",
			});
		}
		if (scenario === "cancel") fireEvent.keyDown(box(), { key: "Escape" });
		if (scenario === "changed") act(() => useWorkNewStore.getState().change({ projectId: "elsewhere" }));
		fixture.support = scenario === "unavailable" || scenario === "older" ? scenario : "ready";
		await act(async () => { view.rerender(<WorkNewComposer launch={launch} />); });
		if (scenario === "ready" || scenario === "manual") {
			expect(launch).toHaveBeenCalledOnce();
			expect(launch.mock.calls[0][0]).toMatchObject({ autoProvider: scenario === "ready", body: "First task" });
		} else {
			expect(launch).not.toHaveBeenCalled();
			expect(box()).toHaveProperty("value", "First task");
			expect(box()).toHaveProperty("readOnly", false);
			if (scenario === "older") expect(document.body.textContent).toContain(t("work.new.autoOlderLocal"));
			if (scenario === "unavailable") {
				expect(document.body.textContent).toContain(t("work.new.checksIncomplete"));
				fixture.retryProfile.mockImplementationOnce(() => { fixture.support = "checking"; });
				await act(async () => { fireEvent.click(screen.getByText(t("common.retry"))); });
				expect(fixture.retryProfile).toHaveBeenCalledOnce();
				expect(launch).not.toHaveBeenCalled();
				fixture.support = "ready";
				await act(async () => { view.rerender(<WorkNewComposer launch={launch} />); });
				expect(launch).toHaveBeenCalledOnce();
				expect(launch.mock.calls[0][0]).toMatchObject({ autoProvider: true, body: "First task" });
			}
		}
	},
);
