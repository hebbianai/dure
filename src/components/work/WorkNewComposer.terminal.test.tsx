// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
	completeQuickDispatchIntent,
	readQuickDispatchIntents,
	reopenQuickDispatchIntent,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import { followQuickDispatchIntents, runQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchRun";
import { buildQuickDispatchPrompt } from "@/lib/agents/quickDispatch/quickDispatchPrompt";
import { ensureRemoteManagedAgentRuntime } from "@/lib/sessions/launch/remoteManagedAgentRuntime";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { NEW_AGENT_DRAFT, type NewAgentChoices } from "@/lib/work/newAgentDraft";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { normalizePersistedState, persistedSlice } from "@/lib/persistence/persistedAppState";
import {
	DURABLE_APP_STORE_NAME,
	PERSIST_VERSION,
	durableAppStorage,
	rehydrateAppStoreFromDurableStorage,
	useStore,
} from "@/store";
import { anotherWindowsTurn } from "@/test/anotherWindowsTurn";
import { WorkNewComposer } from "./WorkNewComposer";

const edge = vi.hoisted(() => ({
	overlay: vi.fn(),
	copy: vi.fn(),
	browse: vi.fn(),
	inspect: vi.fn(),
	save: vi.fn(),
	defaults: vi.fn(),
	exec: vi.fn(),
	provision: vi.fn(),
	create: vi.fn(),
	prompt: vi.fn(),
	catalog: vi.fn(),
	open: vi.fn(),
	signInPane: vi.fn(),
}));
vi.mock("@tauri-apps/api/webviewWindow", async (original) => ({
	...(await original<typeof import("@tauri-apps/api/webviewWindow")>()),
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	listDureBackendProfilesIfAny: async () => [],
	resolveSshHostDureBackendRouteAuthority: async () => undefined,
}));
vi.mock("@/lib/ipc/dureBackend", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureBackend")>()),
	createDureBackendRequester: () => edge.defaults,
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	browseRemoteDirectory: edge.browse,
	remoteProjectDirectory: edge.inspect,
	prepareTrustedSshTarget: async ([host]: { id: string }[]) => ({ hostId: host.id, host: "build.test" }),
	uploadSshFilesToTempDirectory: edge.save,
	sshExecOnce: edge.exec,
	provisionWorktreeCommand: edge.provision,
	remoteHmuxKnownHostTrust: async ({ id }: { id: string }) => ({
		schemaVersion: 1,
		hostId: id,
		hostKeyFingerprints: ["SHA256:abcdefghijklmnop"],
	}),
	remoteHmuxManagedCreateAdvance: edge.create,
	remoteHmuxInitialAgentPrompt: edge.prompt,
	remoteHmuxCatalog: edge.catalog,
	sshPrepareAccountOverlay: edge.overlay,
	sshCopyAccount: edge.copy,
}));
vi.mock("@/lib/workspace/dock", async (original) => ({
	...(await original<typeof import("@/lib/workspace/dock")>()),
	openAgentPanelOnDesktop: edge.open,
	openAgentPanel: edge.signInPane,
	withDesktopDockview: (_id: string, open: () => void) => open(),
}));

const host = {
	id: "build",
	name: "Build",
	user: "dev",
	host: "build.test",
	port: 22,
	auth: "password" as const,
	secretId: "ssh-build",
};
const other = { ...host, id: "lab", name: "Lab", host: "lab.test" };
const project = {
	id: "repo",
	name: "Repo",
	path: "/repo",
	kind: "ssh" as const,
	sshHostId: host.id,
	isRepo: true,
};
const choices: NewAgentChoices = {
	projectId: project.id,
	hostId: host.id,
	provider: "codex",
	name: "Check logs",
	accountId: null,
	accountChoice: "app_selected",
	reportsTo: null,
	model: "gpt-test",
	effort: "high",
	permission: "auto_edit",
	checkouts: { repo: { kind: "own" } },
};
const note = {
	body: "Look for a race",
	files: [{ fileName: "log.txt", dataB64: "YQ==", mediaType: "text/plain", bytes: 1 }],
};
function deferred<T>() {
	let resolve!: (value: T) => void;
	const promise = new Promise<T>((done) => {
		resolve = done;
	});
	return { promise, resolve };
}
const head = "b".repeat(40);
const draft = () => draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT);
const change = (patch: Partial<ReturnType<typeof draft>>) =>
	useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => patch);
const button = (name = "Start in a terminal") => screen.getByRole<HTMLButtonElement>("button", { name });
const intents = () => readQuickDispatchIntents();
const journal = "dure:quick-dispatch-intents:v1";
const ready = { code: 0, stdout: "codex-cli 0.200.0", stderr: "" };
function created({ sessionId, workspaceId }: { sessionId: string; workspaceId: string }, accepted = true) {
	const session = {
		sessionId,
		workspaceId,
		sessionClass: "managed",
		lifecycle: "ready",
		runnerPrincipal: "principal",
		runnerInstance: "instance",
		channelEpoch: "7",
		hostInstanceId: "host-instance",
		terminalEpoch: "terminal-epoch",
		sessionName: "check-logs",
		providerId: "codex",
		capabilities: ["screen_snapshot"],
		supportedProtocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
	};
	edge.catalog.mockResolvedValue({ schemaVersion: 1, hostId: host.id, sessions: [session] });
	return {
		state: "current",
		receipt: { session, idempotencyKey: sessionId, initialPromptAccepted: accepted },
	};
}
beforeEach(async () => {
	setLang("en");
	localStorage.removeItem(journal);
	vi.resetAllMocks();
	edge.overlay.mockRejectedValue(new Error("remote_credential_unavailable"));
	edge.copy.mockRejectedValue(new Error("remote_credential_copy_needs_choice"));
	edge.defaults.mockResolvedValue({
		backend: { id: "local", generation: "one" },
		result: {
			schemaVersion: 1,
			document: {
				schemaVersion: 1,
				defaults: {},
				revision: 0,
				fingerprint: `sha256:${"0".repeat(64)}`,
			},
		},
	});
	edge.browse.mockResolvedValue({ path: "/picked", isRepo: false, entries: [] });
	edge.inspect.mockResolvedValue({ path: "/picked", isRepo: false, origin: null });
	edge.exec.mockImplementation(async (_, cmd: string) =>
		cmd.includes("HEAD^{commit}") ? { ...ready, stdout: head } : ready,
	);
	edge.provision.mockImplementation(async ({ worktreePath }) => ["make worktree", worktreePath]);
	edge.save.mockResolvedValue(["/saved/log.txt"]);
	edge.create.mockImplementation(async (request) => created(request));
	edge.prompt.mockResolvedValue({});
	await durableAppStorage.transact(DURABLE_APP_STORE_NAME, () => ({
		value: {
			version: PERSIST_VERSION,
			state: {
				...persistedSlice(normalizePersistedState({})),
				sshHosts: [host, other],
				projects: [project],
				spaces: [{ id: "space", name: "Space" }],
			},
		},
		result: undefined,
	}));
	await rehydrateAppStoreFromDurableStorage();
	useStore.setState({ activeSpaceId: "space" });
	useWorkNewStore.setState({ open: true, choices, attempt: null, started: null });
	useWorkConversationStore.setState({ selected: null });
	useComposerDrafts.setState({ drafts: new Map() });
	change(note);
});
afterEach(async () => {
	cleanup();
	await durableAppStorage.flush();
});

async function show(patch: Partial<NewAgentChoices> = {}) {
	useWorkNewStore.setState({ choices: { ...choices, ...patch } });
	render(<WorkNewComposer />);
	await act(async () => {});
	return button(t("work.new.startInTerminal"));
}
async function press(start = button()) {
	await act(async () => void fireEvent.click(start));
	await waitFor(() => expect(draft().sending).toBe(false));
}
function started() {
	expect(useStore.getState().agents).toHaveLength(1);
	const [agent] = useStore.getState().agents;
	expect(useWorkNewStore.getState().open).toBe(false);
	expect(useWorkConversationStore.getState().selected).toBe(`local\n${agent.id}`);
	expect(draft()).toMatchObject({ body: "", files: [], sending: false });
	expect(intents()).toEqual([]);
	expect(edge.open).toHaveBeenCalledExactlyOnceWith("space", expect.objectContaining({ id: agent.id }));
	return agent;
}

it.each([false, true])("hands off once to SSH with the exact v1 choices (worktree %s)", async (worktree) => {
	const start = await show(worktree ? { checkouts: undefined } : {});
	const saved = deferred<string[]>();
	edge.save.mockReturnValueOnce(saved.promise);
	const creating = deferred<void>();
	edge.create.mockImplementationOnce(async (request) => {
		await creating.promise;
		return created(request);
	});
	fireEvent.click(start);
	fireEvent.click(start);
	expect(start.disabled).toBe(true);
	expect(document.querySelector('[data-slot="work-new-starting"]')?.textContent).toContain("Build");
	await waitFor(() => expect(edge.save).toHaveBeenCalledOnce());
	expect(draft()).toMatchObject({ ...note, sending: true });
	expect(intents()).toEqual([]);
	await act(async () => saved.resolve(["/saved/log.txt"]));
	await waitFor(() => expect(edge.create).toHaveBeenCalledOnce());
	expect(draft()).toMatchObject({ body: "", files: [], sending: true });
	expect(edge.save).toHaveBeenCalledWith({ host: host.host }, [{ fileName: "log.txt", dataB64: "YQ==" }]);
	const [{ intentId }] = intents();
	const id = `agent-${intentId}`;
	expect(JSON.parse(localStorage.getItem(journal)!)).toEqual({
		schemaVersion: 1,
		intents: [
			{
				schemaVersion: 1,
				intentId,
				createdAtMs: expect.any(Number),
				state: "pending",
				startedBy: "app",
				projectId: project.id,
				providerId: "codex",
				accountId: null,
				promptText: note.body,
				remoteTarget: {
					hostId: host.id,
					path: project.path,
					host: host.host,
					user: host.user,
					port: 22,
					registrationGeneration: null,
					sshConfigAlias: null,
				},
				attachmentPaths: ["/saved/log.txt"],
				model: choices.model,
				effort: choices.effort,
				permissionOverride: choices.permission,
				typedName: choices.name,
				resolvedName: "check-logs",
				useWorktree: worktree,
				runSetup: false,
				resolvedSetupCommand: null,
				resolvedBaseSha: worktree ? head : null,
			},
		],
	});
	const cwd = worktree ? "/repo/.worktrees/check-logs" : project.path;
	if (worktree)
		expect(edge.provision).toHaveBeenCalledWith(
			expect.objectContaining({ baseRef: head, worktreePath: cwd }),
		);
	else expect(edge.provision).not.toHaveBeenCalled();
	const [request] = edge.create.mock.calls[0];
	expect(request).toMatchObject({
		cwd,
		sessionId: id,
		idempotencyKey: id,
		providerId: choices.provider,
		target: { hostId: host.id, auth: "password" },
		launchOptions: { model: choices.model, effort: choices.effort, permissionOverride: choices.permission },
		initialPrompt: expect.stringContaining(note.body),
	});
	expect(request.initialPrompt).toContain("/saved/log.txt");
	const second = runQuickDispatch(intents()[0]);
	await act(async () => {
		creating.resolve();
		await second;
	});
	expect(edge.create).toHaveBeenCalledOnce();
	expect(started()).toMatchObject({ id, displayName: choices.name, worktreePath: cwd });
});

it("picks the remote folder over SSH and waits for the next press, even for files alone", async () => {
	change({ body: " " });
	await press(await show({ projectId: null, checkouts: undefined }));
	expect(edge.browse).toHaveBeenCalledWith(expect.objectContaining({ id: host.id }), undefined);
	await act(async () => void fireEvent.click(button(t("ssh.projectBrowser.openFolder"))));
	expect(useWorkNewStore.getState().choices?.folderPath).toBe("/picked");
	expect(edge.inspect).not.toHaveBeenCalled();
	expect(edge.create).not.toHaveBeenCalled();
	expect(edge.save).not.toHaveBeenCalled();
	await press();
	expect(edge.inspect).toHaveBeenCalledWith(expect.objectContaining({ id: host.id }), "/picked");
	expect(edge.provision).not.toHaveBeenCalled();
	expect(edge.create.mock.calls[0][0].initialPrompt).toContain("/saved/log.txt");
	expect(started().worktreePath).toBe("/picked");
});

it("disables the button for an empty draft and during an attachment read", async () => {
	change({ body: "  ", files: [] });
	const start = await show();
	expect(start.disabled).toBe(true);
	act(() => change({ body: "Go" }));
	expect(start.disabled).toBe(false);
	const read = deferred<ArrayBuffer>();
	const file = new File(["a"], "a.txt", { type: "text/plain" });
	file.arrayBuffer = () => read.promise;
	fireEvent.change(document.querySelector('input[type="file"]')!, { target: { files: [file] } });
	expect(start.disabled).toBe(true);
	fireEvent.click(start);
	await act(async () => read.resolve(new Uint8Array([97]).buffer));
	expect(start.disabled).toBe(false);
	expect(draft().files).toHaveLength(1);
	expect(edge.create).not.toHaveBeenCalled();
});

it.each([
	[{ accountId: "server-login" }, "That account's sign-in can't be used."],
	[{ accountChoice: "automatic" }, "That account's sign-in can't be used."],
	[{ reportsTo: "lead" }, "An agent started in a terminal can’t report to another agent."],
	[
		{ checkouts: { repo: { kind: "existing", path: "/other", branch: "test" } } },
		"Choose the folder itself or a new worktree from the current commit to start in a terminal.",
	],
	[
		{ checkouts: { repo: { kind: "new", baseBranch: "main" } } },
		"Choose the folder itself or a new worktree from the current commit to start in a terminal.",
	],
	[{ model: "bad model" }, "Use only letters, numbers and . _ - / : [ ], with no spaces."],
	[{ effort: "bad effort" }, "Choose a different effort setting to start in a terminal."],
	[
		{ provider: "amp", permission: "auto_edit" },
		"Choose a different permissions setting to start in a terminal.",
	],
] satisfies [Partial<NewAgentChoices>, string][])(
	"explains an unsupported choice %j without losing anything",
	async (patch, message) => {
		await press(await show(patch));
		expect(document.body.textContent).toContain(message);
		expect(useWorkNewStore.getState().choices).toEqual({ ...choices, ...patch });
		expect(draft()).toMatchObject(note);
		expect(edge.save).not.toHaveBeenCalled();
		expect(edge.create).not.toHaveBeenCalled();
		expect(intents()).toEqual([]);
	},
);

it.each(["한".repeat(5462), "a".repeat(16380)])(
	"counts UTF-8 bytes including the uploaded file references",
	async (body) => {
		change({ body });
		await press(await show());
		expect(document.body.textContent).toContain(t("agents.quickDispatch.promptTooLong"));
		expect(draft()).toMatchObject({ ...note, body });
		expect(intents()).toEqual([]);
		expect(edge.create).not.toHaveBeenCalled();
	},
);

it.each(["offline", "executable_not_found", "cwd_unavailable", "upload", "defaults"])(
	"returns a draft that failed before registration (%s) to exactly one place, ready to try again",
	async (failure) => {
		const start = await show();
		let first: ReturnType<typeof intents>[number] | undefined;
		if (failure === "upload") edge.save.mockResolvedValueOnce([]);
		else if (failure === "defaults")
			edge.defaults.mockImplementationOnce(async () => {
				first = intents()[0];
				throw new Error("disconnected");
			});
		else
			edge.exec.mockImplementationOnce(async () => {
				first = intents()[0];
				if (failure === "offline") throw new Error("offline");
				return { code: 1, stdout: `dure.remote-preflight.v1:${failure}`, stderr: "failed" };
			});
		await press(start);
		if (failure === "upload") expect(document.body.textContent).toContain(t("files.transfer.prepareInvalid"));
		expect(draft()).toMatchObject({ ...note, sending: false });
		expect(useWorkNewStore.getState()).toMatchObject({ choices, open: true });
		expect(intents()).toEqual([]);
		expect(useStore.getState().agents).toEqual([]);
		expect(edge.create).not.toHaveBeenCalled();
		await press();
		const agent = started();
		if (failure !== "upload") {
			expect(first?.startedBy).toBe("app");
			expect(agent.id).toBe(`agent-${first?.intentId}`);
		}
	},
);

it("retries an unanswered create on the same registration, also after the app resumes the saved start", async () => {
	edge.create.mockRejectedValueOnce(new Error("lost reply"));
	await press(await show());
	const [failed] = intents();
	expect(failed.state).toBe("failed");
	expect(draft().body).toBe("");
	const id = edge.create.mock.calls[0][0].sessionId;
	await press(button(t("common.retry")));
	await waitFor(() => expect(intents()).toEqual([]));
	expect(edge.create.mock.calls[1][0].sessionId).toBe(id);
	expect(useWorkNewStore.getState().open).toBe(false);
	expect(useWorkConversationStore.getState().selected).toBe(`local\n${id}`);
	expect(edge.open).toHaveBeenCalledTimes(1);
	expect(intents()).toEqual([]);
	cleanup();
	await durableAppStorage.flush();
	const { failure: _failure, ...pending } = failed;
	localStorage.setItem(
		journal,
		JSON.stringify({ schemaVersion: 1, intents: [{ ...pending, state: "pending" }] }),
	);
	await rehydrateAppStoreFromDurableStorage();
	const stop = followQuickDispatchIntents();
	try {
		await waitFor(() => expect(intents()).toEqual([]));
		expect(edge.create).toHaveBeenCalledTimes(2);
		expect(useStore.getState().agents.map((agent) => agent.id)).toEqual([id]);
		expect(edge.prompt).not.toHaveBeenCalled();
	} finally {
		stop();
	}
});

it("does not replay a stale retry after another window dismissed the failure", async () => {
	edge.create.mockRejectedValueOnce(new Error("lost reply"));
	await press(await show());
	const [failed] = intents();
	const turn = await anotherWindowsTurn(journal);
	const dismissed = completeQuickDispatchIntent(failed.intentId);
	try {
		fireEvent.click(button(t("common.retry")));
	} finally {
		turn.end();
	}
	await act(async () => dismissed);
	await waitFor(() => expect(draft().sending).toBe(false));
	expect(edge.create).toHaveBeenCalledOnce();
	expect(intents()).toEqual([]);
	expect(useWorkNewStore.getState().open).toBe(true);
});

it("opens the registered agent's pane for server sign-in and keeps showing the unsent request", async () => {
	useStore.setState({
		accounts: [{ id: "acc-work", name: "Work", provider: "codex", dir: "/accounts/codex-work" }],
	});
	await press(await show({ accountId: "acc-work" }));
	expect(edge.create).not.toHaveBeenCalled();
	// The message was not sent, so New stays with the reason and Try again.
	expect(useWorkNewStore.getState().open).toBe(true);
	expect(document.body.textContent).toContain("“Work” isn't signed in on");
	expect(button(t("common.retry")).disabled).toBe(false);
	expect(draft()).toMatchObject(note);
	expect(box().value).toBe(note.body);
	expect(send().hasAttribute("aria-disabled")).toBe(false);
	expect(button().disabled).toBe(false);
	expect(edge.signInPane).toHaveBeenCalledWith(
		"space",
		expect.objectContaining({ credentialId: "acc-work" }),
		undefined,
	);
	expect(intents()[0]).toMatchObject({
		promptText: note.body,
		failure: { code: "account_server_sign_in_needed" },
	});
});

const login = { id: "acc-work", name: "Work", provider: "codex" as const, dir: "/accounts/codex-work" };
const send = () => button(t("agents.chat.send"));
const box = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: t("agents.chat.composerLabel") });
const retry = () => button(t("common.retry"));
const extra = { ...note.files[0], fileName: "extra.txt", dataB64: "Yg==" };
async function waiting(patch: Partial<NewAgentChoices> = {}) {
	useStore.setState({ accounts: [login] });
	await press(await show({ accountId: login.id, ...patch }));
	expect(edge.create).not.toHaveBeenCalled();
	expect(useStore.getState().agents).toHaveLength(1);
	return intents()[0];
}

it("offers this computer's accounts, which the server has no backend to list", async () => {
	const openAccounts = async (provider: "codex" | "kimi") => {
		useStore.setState({ accounts: [{ ...login, provider }] });
		await show({ provider });
		fireEvent.keyDown(button(t("work.new.runSettings")), { key: "Enter" });
		const accounts = screen.getByRole("menuitem", { name: new RegExp(`^${t("work.new.account")}`) });
		fireEvent.keyDown(accounts, { key: "ArrowRight" });
		await screen.findByRole("menuitem", { name: t("agents.account.defaultCli") });
		return screen.queryByRole("menuitem", { name: /^Work\b/ });
	};
	const work = await openAccounts("codex");
	await act(async () => void fireEvent.click(work!));
	expect(useWorkNewStore.getState().choices).toMatchObject({ hostId: host.id, accountId: login.id });
	cleanup();
	// A start in a terminal can't take this provider's account.
	expect(await openAccounts("kimi")).toBeNull();
});

it("keeps the message visible while the server checks the account", async () => {
	useStore.setState({ accounts: [login] });
	const checking = deferred<void>();
	edge.overlay.mockImplementationOnce(async () => {
		await checking.promise;
		throw new Error("remote_credential_unavailable");
	});
	fireEvent.click(await show({ accountId: login.id }));
	await waitFor(() => expect(edge.overlay).toHaveBeenCalledOnce());
	const visible = { body: box().value, files: draft().files };
	await act(async () => checking.resolve());
	await waitFor(() => expect(draft().sending).toBe(false));
	expect(visible).toEqual(note);
	expect(draft()).toMatchObject(note);
	expect(useStore.getState().agents).toHaveLength(1);
	expect(edge.create).not.toHaveBeenCalled();
});

it.each(["en", "ko"] as const)("explains both refusals only in New (%s)", async (lang) => {
	await ensureLangLoaded(lang);
	setLang(lang);
	useStore.setState({ accounts: [login] });
	await show({ accountId: login.id });
	const suffix =
		lang === "ko" ? "그런 다음 다시 시도하면 메시지를 보냅니다." : "Then try again to send your message.";
	for (const canCopy of [true, false]) {
		if (!canCopy) edge.copy.mockRejectedValueOnce(new Error("credential_transfer_unavailable"));
		await press(button(t("work.new.startInTerminal")));
		const plain = t(canCopy ? "agents.serverSignIn.refused" : "agents.serverSignIn.refusedNothingToCopy", {
			account: login.name,
			host: host.name,
		});
		expect(intents()[0].failure?.message).toBe(plain);
		expect(document.body.textContent).toContain(`${plain} ${suffix}`);
		expect(box().value).toBe(note.body);
		expect(useStore.getState().agents).toHaveLength(1);
	}
});

it("shows the whole sign-in request in the window's language without rewriting it", async () => {
	const original = await waiting();
	cleanup();
	await ensureLangLoaded("ko");
	setLang("ko");
	render(<WorkNewComposer />);
	await act(async () => {});
	const plain = t("agents.serverSignIn.refused", { account: login.name, host: host.name });
	expect(document.body.textContent).toContain(`${plain} 그런 다음 다시 시도하면 메시지를 보냅니다.`);
	expect(intents()).toEqual([original]);
});

it.each(["Send", "Enter", "terminal", "retry"])(
	"sends the visible draft once after sign-in via %s",
	async (action) => {
		const original = await waiting({ checkouts: undefined });
		const edited = action !== "Send";
		const body = edited ? "These are the new words" : note.body;
		if (edited) fireEvent.change(box(), { target: { value: body } });
		if (action === "Enter") act(() => change({ files: [] }));
		if (action === "terminal" || action === "retry") {
			act(() => change({ files: action === "terminal" ? [...draft().files, extra] : [extra] }));
			edge.save.mockResolvedValueOnce(["/more/extra.txt"]);
		}
		edge.overlay.mockResolvedValue({});
		const release = deferred<void>();
		edge.create.mockImplementationOnce(async (request) => {
			await release.promise;
			return created(request);
		});
		const submit =
			action === "Enter"
				? () => fireEvent.keyDown(box(), { key: "Enter" })
				: () => fireEvent.click(action === "retry" ? retry() : action === "terminal" ? button() : send());
		submit();
		fireEvent.click(button());
		await waitFor(() => expect(edge.create).toHaveBeenCalledOnce());
		const paths =
			action === "Enter"
				? []
				: action === "terminal"
					? ["/saved/log.txt", "/more/extra.txt"]
					: action === "retry"
						? ["/more/extra.txt"]
						: ["/saved/log.txt"];
		const { failure: _failure, ...pinned } = original;
		expect(intents()).toEqual([
			{
				...pinned,
				state: "pending",
				createdAtMs: expect.any(Number),
				promptText: body,
				attachmentPaths: paths,
			},
		]);
		expect(box().value).toBe(body);
		expect(edge.provision).toHaveBeenCalledOnce();
		expect(edge.save).toHaveBeenCalledTimes(paths.includes("/more/extra.txt") ? 2 : 1);
		if (paths.includes("/more/extra.txt"))
			expect(edge.save.mock.calls[1][1]).toEqual([{ fileName: "extra.txt", dataB64: "Yg==" }]);
		const [request] = edge.create.mock.calls[0];
		expect(request.initialPrompt).toBe(buildQuickDispatchPrompt(body, paths));
		expect(request.sessionId).toBe(`agent-${original.intentId}`);
		await act(async () => release.resolve());
		await waitFor(() => expect(draft().sending).toBe(false));
		expect(started().id).toBe(request.sessionId);
		expect(edge.prompt).not.toHaveBeenCalled();
	},
);

it("recovers the last saved edit and server files once on restart and keeps later edits", async () => {
	const original = await waiting();
	act(() => change({ body: "Saved edit", files: [extra] }));
	edge.save.mockResolvedValueOnce(["/more/extra.txt"]);
	await press(retry());
	expect(intents()[0]).toMatchObject({
		intentId: original.intentId,
		promptText: "Saved edit",
		attachmentPaths: ["/more/extra.txt"],
	});
	cleanup();
	await durableAppStorage.flush();
	await rehydrateAppStoreFromDurableStorage();
	useStore.setState({ accounts: [login] });
	useComposerDrafts.setState({ drafts: new Map() });
	useWorkNewStore.setState({ open: false, choices: null });
	render(<WorkNewComposer />);
	await waitFor(() => expect(box().value).toBe("Saved edit"));
	expect(draft().files.map((file) => file.fileName)).toEqual(["extra.txt"]);
	expect(useWorkNewStore.getState().choices).toMatchObject({
		...choices,
		accountId: login.id,
		accountChoice: "fixed",
	});
	act(() => change({ body: "Typed after restart" }));
	cleanup();
	render(<WorkNewComposer />);
	await act(async () => {});
	expect(box().value).toBe("Typed after restart");
	expect(draft().files).toHaveLength(1);
	edge.overlay.mockResolvedValue({});
	await press(send());
	expect(edge.save).toHaveBeenCalledTimes(2);
	expect(edge.create).toHaveBeenCalledOnce();
	expect(edge.create.mock.calls[0][0].initialPrompt).toBe(
		buildQuickDispatchPrompt("Typed after restart", ["/more/extra.txt"]),
	);
	expect(started().id).toBe(`agent-${original.intentId}`);
});

it.each([false, true])(
	"retires a sent copy in another window without clearing newer text (edited %s)",
	async (edited) => {
		const expected = await waiting();
		edge.overlay.mockResolvedValue({});
		const release = deferred<void>();
		edge.create.mockImplementationOnce(async (request) => {
			await release.promise;
			return created(request);
		});
		let run!: ReturnType<typeof runQuickDispatch>;
		await act(async () => {
			const claimed = await reopenQuickDispatchIntent(expected.intentId, undefined, {
				expected,
				promptText: "Edited in the other window",
				attachmentPaths: [],
				stillCurrent: () => true,
			});
			run = runQuickDispatch(claimed);
		});
		await waitFor(() => expect(edge.create).toHaveBeenCalledOnce());
		expect(button().disabled).toBe(true);
		if (edited) act(() => change({ body: "New words" }));
		fireEvent.click(button());
		await act(async () => {
			release.resolve();
			await run;
		});
		expect(draft().body).toBe(edited ? "New words" : "");
		if (!edited) {
			expect(draft().files).toHaveLength(0);
			expect(button().disabled).toBe(true);
		}
		expect(edge.create).toHaveBeenCalledOnce();
		expect(edge.create.mock.calls[0][0].initialPrompt).toBe("Edited in the other window");
		expect(useStore.getState().agents.map((a) => a.id)).toEqual([`agent-${expected.intentId}`]);
	},
);

it("keeps the same request when a new upload fails or the edited message is too long", async () => {
	const entry = await waiting();
	act(() => change({ files: [extra] }));
	edge.save.mockResolvedValueOnce([]);
	await press(retry());
	expect(draft().files).toEqual([extra]);
	expect(intents()).toEqual([entry]);
	act(() => change({ body: "a".repeat(16385) }));
	await press(send());
	expect(document.body.textContent).toContain(t("agents.quickDispatch.promptTooLong"));
	expect(intents()).toEqual([entry]);
	expect(edge.create).not.toHaveBeenCalled();
	expect(useStore.getState().agents).toHaveLength(1);
});

it("does not replace a draft written before recovery", async () => {
	await waiting();
	cleanup();
	change({ body: "Other words", files: [extra] });
	render(<WorkNewComposer />);
	await act(async () => {});
	expect(draft()).toMatchObject({ body: "Other words", files: [extra] });
	expect(edge.create).not.toHaveBeenCalled();
});

it("Close leaves the edited text, files and agent and restores the usual Send guard", async () => {
	const original = await waiting();
	act(() => change({ body: "Keep this" }));
	await press(button(t("common.close")));
	expect(intents()).toEqual([]);
	expect(draft()).toMatchObject({ ...note, body: "Keep this" });
	expect(useStore.getState().agents.map((a) => a.id)).toEqual([`agent-${original.intentId}`]);
	expect(send().getAttribute("aria-disabled")).toBe("true");
	fireEvent.keyDown(box(), { key: "Enter" });
	expect(edge.create).not.toHaveBeenCalled();
});

it.each([
	{ model: "other" },
	{ effort: "low" },
	{ permission: "inherit" as const },
	{ name: "Another name" },
])("explains a changed agent setting %j without sending or starting", async (patch) => {
	const original = await waiting();
	act(() => useWorkNewStore.getState().change(patch));
	edge.overlay.mockResolvedValue({});
	await press(send());
	expect(document.body.textContent).toContain("Restore the original settings");
	expect(intents()).toEqual([original]);
	expect(draft()).toMatchObject(note);
	expect(edge.create).not.toHaveBeenCalled();
	expect(useStore.getState().agents).toHaveLength(1);
});

it.each([
	{ hostId: other.id },
	{ projectId: null, folderPath: "/other" },
	{ provider: "claude" as const },
	{ accountId: null },
	{ checkouts: { repo: { kind: "new" as const } } },
])("never sends a different destination %j to the waiting agent", async (patch) => {
	const original = await waiting();
	act(() => useWorkNewStore.getState().change(patch));
	expect(send().getAttribute("aria-disabled")).toBe("true");
	fireEvent.keyDown(box(), { key: "Enter" });
	if ("hostId" in patch) expect(screen.queryByText(t("common.retry"))).toBeNull();
	else expect(retry().disabled).toBe(true);
	expect(edge.create).not.toHaveBeenCalled();
	expect(intents()).toEqual([original]);
	expect(draft()).toMatchObject(note);
});

it("respects Close in another window while uploading an edit", async () => {
	const original = await waiting();
	const saved = deferred<string[]>();
	edge.save.mockReturnValueOnce(saved.promise);
	act(() => change({ body: "Do not send", files: [extra] }));
	fireEvent.click(retry());
	await waitFor(() => expect(edge.save).toHaveBeenCalledTimes(2));
	await act(async () => {
		await completeQuickDispatchIntent(original.intentId, undefined, original);
		saved.resolve(["/more/extra.txt"]);
	});
	await waitFor(() => expect(draft().sending).toBe(false));
	expect(intents()).toEqual([]);
	expect(edge.create).not.toHaveBeenCalled();
	expect(draft()).toMatchObject({ body: "Do not send", files: [extra] });
	expect(document.body.textContent).not.toContain(t("work.new.recoverySaveFailed"));
});

it("keeps a retry that is uploading a new file on its own server", async () => {
	const original = await waiting();
	const saved = deferred<string[]>();
	edge.save.mockReturnValueOnce(saved.promise);
	act(() => change({ files: [extra] }));
	fireEvent.click(retry());
	await waitFor(() => expect(edge.save).toHaveBeenCalledTimes(2));
	await act(async () => {
		useWorkNewStore.getState().change({ hostId: other.id });
		change({ body: "Lab note" });
		saved.resolve(["/more/extra.txt"]);
	});
	await waitFor(() => expect(draft().sending).toBe(false));
	expect(intents()).toEqual([original]);
	expect(edge.create).not.toHaveBeenCalled();
	expect(box().value).toBe("Lab note");
});

it.each([true, false])(
	"writes once to an already running agent after sign-in (confirmed %s)",
	async (confirmed) => {
		const original = await waiting();
		edge.overlay.mockResolvedValue({});
		await act(async () => {
			await ensureRemoteManagedAgentRuntime(useStore.getState().agents[0], { columns: 120, rows: 30 });
		});
		expect(edge.create.mock.calls[0][0].initialPrompt).toBeUndefined();
		act(() => change({ body: "Now running", files: [] }));
		if (!confirmed)
			edge.prompt.mockRejectedValueOnce({
				code: "lost_reply",
				deliveryState: "unknown",
				message: "lost reply",
			});
		await press(retry());
		expect(edge.create).toHaveBeenCalledOnce();
		expect(edge.prompt).toHaveBeenCalledOnce();
		expect(edge.prompt.mock.calls[0][0].prompt).toBe("Now running");
		expect(draft()).toMatchObject({ body: "", files: [] });
		if (confirmed) expect(started().id).toBe(`agent-${original.intentId}`);
		else {
			expect(intents()[0].failure?.doNotReplay).toBe(true);
			expect(document.body.textContent).toContain(t("work.new.promptUncertain"));
			expect(screen.queryByText(t("common.retry"))).toBeNull();
			expect(send().getAttribute("aria-disabled")).toBe("true");
		}
	},
);

it("keeps the pane and offers no replay after an unknown first message delivery", async () => {
	edge.create.mockImplementationOnce(async (request) => created(request, false));
	edge.prompt.mockRejectedValueOnce({ code: "lost_reply", deliveryState: "unknown", message: "lost reply" });
	await press(await show());
	expect(edge.prompt).toHaveBeenCalledOnce();
	expect(edge.open).toHaveBeenCalledOnce();
	expect(intents()[0].failure?.doNotReplay).toBe(true);
	expect(document.body.textContent).toContain(t("work.new.promptUncertain"));
	expect(screen.queryByRole("button", { name: t("common.retry") })).toBeNull();
	expect(draft()).toMatchObject({ body: "", files: [], sending: false });
	expect(button().disabled).toBe(true);
});

it.each(["server", "text"])(
	"does not replace a newer %s with the result of an earlier start",
	async (which) => {
		const start = await show();
		const creating = deferred<void>();
		edge.create.mockImplementationOnce(async (request) => {
			await creating.promise;
			return created(request);
		});
		fireEvent.click(start);
		await waitFor(() => expect(edge.create).toHaveBeenCalledOnce());
		await act(async () => {
			if (which === "server") useWorkNewStore.getState().change({ hostId: other.id });
			else change({ body: "New text" });
			creating.resolve();
		});
		await waitFor(() => expect(intents()).toEqual([]));
		expect(useWorkNewStore.getState().open).toBe(true);
		expect(useWorkConversationStore.getState().selected).toBeNull();
		expect(draft().sending).toBe(false);
		if (which === "server") expect(document.body.textContent).toContain("Lab signs in");
		else expect(draft().body).toBe("New text");
	},
);

it("keeps the failed launch with its own server, away from the newly chosen one", async () => {
	const start = await show();
	const reply = deferred<void>();
	edge.create.mockImplementationOnce(async () => {
		await reply.promise;
		throw new Error("Lost Build");
	});
	fireEvent.click(start);
	await waitFor(() => expect(edge.create).toHaveBeenCalledOnce());
	await act(async () => {
		useWorkNewStore.getState().change({ hostId: other.id });
		change({ body: "Lab note" });
		reply.resolve();
	});
	await waitFor(() => expect(draft().sending).toBe(false));
	expect(intents()[0].failure?.message).toBe("Lost Build");
	expect(document.body.textContent).not.toContain("Lost Build");
	expect(draft().body).toBe("Lab note");
});

it("leaves a changed draft alone while another window has the journal", async () => {
	const start = await show();
	const turn = await anotherWindowsTurn(journal);
	try {
		fireEvent.click(start);
		await waitFor(() => expect(edge.save).toHaveBeenCalledOnce());
		expect(draft()).toMatchObject({ ...note, sending: true });
		act(() => change({ body: "Changed before handoff" }));
	} finally {
		turn.end();
	}
	await waitFor(() => expect(draft().sending).toBe(false));
	expect(intents()).toEqual([]);
	expect(draft()).toMatchObject({ ...note, body: "Changed before handoff" });
	expect(edge.create).not.toHaveBeenCalled();
});

it("keeps the draft if storage silently loses the journal write", async () => {
	const start = await show();
	const write = localStorage.setItem;
	const save = vi.spyOn(localStorage, "setItem").mockImplementation((key, value) => {
		if (key !== journal) write(key, value);
	});
	try {
		await press(start);
		expect(document.body.textContent).toContain(t("work.new.recoverySaveFailed"));
		expect(draft()).toMatchObject({ ...note, sending: false });
		expect(intents()).toEqual([]);
		expect(edge.create).not.toHaveBeenCalled();
	} finally {
		save.mockRestore();
	}
});

it("starts with just the note and a generated name", async () => {
	change({ files: [] });
	await press(await show({ name: null, model: null, effort: null, permission: "inherit" }));
	expect(edge.save).not.toHaveBeenCalled();
	expect(edge.create.mock.calls[0][0].initialPrompt).toBe(note.body);
	expect(started().name).toBe("look-for-a-race");
});

it("keeps a non-Latin display name distinct from the worktree name", async () => {
	await press(await show({ name: "로그 확인", checkouts: undefined }));
	expect(started()).toMatchObject({
		displayName: "로그 확인",
		worktreePath: "/repo/.worktrees/look-for-a-race",
	});
});

it("keeps the worktree choice if HEAD has no commit", async () => {
	edge.exec.mockImplementation(async (_, cmd: string) =>
		cmd.includes("HEAD^{commit}") ? { ...ready, code: 1 } : ready,
	);
	await press(await show({ checkouts: undefined }));
	expect(document.body.textContent).toContain(t("agents.quickDispatch.noCommit"));
	expect(draft()).toMatchObject(note);
	expect(intents()).toEqual([]);
	expect(edge.provision).not.toHaveBeenCalled();
	expect(edge.create).not.toHaveBeenCalled();
});

it("declines an account whose folder cannot be used on the server", async () => {
	useStore.setState({
		accounts: [{ id: "acc-work", name: "Work", provider: "codex", dir: "/accounts/work" }],
	});
	await press(await show({ accountId: "acc-work" }));
	expect(document.body.textContent).toContain(t("agents.chat.runtimeRepair.signInCause"));
	expect(draft()).toMatchObject(note);
	expect(edge.save).not.toHaveBeenCalled();
	expect(intents()).toEqual([]);
});
