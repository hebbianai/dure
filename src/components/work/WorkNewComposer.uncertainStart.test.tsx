// @vitest-environment jsdom
// New's box with its real start (#4292): what a start whose agent hasn't
// confirmed the message leaves in it.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, onTestFinished, vi } from "vitest";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { hereKey } from "../../../cli/lib/contracts/start-place.mjs";
import { currentLang, setLang, t } from "@/lib/i18n";
import { NO_PREVIOUS_BACKEND, usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { readNewAgentAttempt } from "@/lib/work/newAgentAttempt";
import { withCheckout } from "@/lib/work/newAgentCheckout";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { useStore } from "@/store";
import { WorkNewComposer } from "./WorkNewComposer";

const backend = vi.hoisted(() => ({ start: vi.fn(), status: vi.fn(), route: vi.fn(), check: vi.fn(), choose: vi.fn(), discard: vi.fn() }));
vi.mock("./useWorkNew", async () => {
	const { useWorkNewStore } = await import("@/lib/work/workNewStore");
	return {
		useWorkNew: () => ({ ...useWorkNewStore(), projects: [], hosts: [], accounts: [{ provider: "codex", id: "other", name: "Research" }], conversations: { rows: [] }, show: vi.fn() }),
	};
});
vi.mock("./useNewAgentName", () => ({ useNewAgentName: () => "Look at the cache" }));
vi.mock("./useWorkConversations", () => ({ useRowName: () => "" }));
vi.mock("./WorkNewRunLine", () => ({ WorkNewRunLine: ({ error }: { error?: string }) => <span>{error}</span> }));
vi.mock("@/components/agents/ProviderInstallCommandRow", () => ({ ProviderInstallGuidance: () => null }));
vi.mock("@/lib/work/cloudPlace", async (original) => ({
	...(await original<typeof import("@/lib/work/cloudPlace")>()),
	chooseCloudPlace: backend.choose,
	checkCloudTask: backend.check,
	discardStart: backend.discard,
}));
vi.mock("@/lib/agents/durableAgentRemoval", () => ({ removeAgentProjectionDurably: async () => {} }));
vi.mock("@/components/ssh/SshHostDialogs", () => ({ AddSshHostDialog: () => null, AddRemoteProjectDialog: () => null }));
vi.mock("@/components/agents/quickDispatch/QuickDispatchFolderDialog", () => ({ QuickDispatchFolderDialog: () => null }));
vi.mock("@/lib/spaces/projectAdd", () => ({ inspectLocalProject: vi.fn() }));
vi.mock("@/lib/agents/projectBackend", () => ({ resolveProjectBackend: backend.route }));
vi.mock("@/lib/agents/agentRuntimeCredentialSwitch", () => ({
	resolveAgentRuntimeCredentialPreparation: ({ action }: { action: { targetCredentialId: string } }) => async () =>
		action.targetCredentialId === "other" ? other : { kind: "provider_default" },
}));
vi.mock("@/lib/ipc/dureAgentStart", () => ({
	createAgentStartClient: () => ({ start: backend.start, status: backend.status }),
}));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => ({ openWith: async () => ({ conversation: "dm-1", principal: "agent-1" }) }),
}));

const route = testDureBackendRouteAuthority("backend-1", "generation-1");
const uncertain = (conversation: unknown) => ({
	backend: route.backend,
	routeAuthority: route,
	result: {
		schemaVersion: 1,
		receipt: {
			schemaVersion: 1,
			operationId: "start-1",
			state: "prompt_delivery_uncertain",
			terminalCode: null,
			recovery: { kind: "do_not_replay_prompt", error_code: "agent_spawn_prompt_behind_workspace_trust" },
			plan: {
				agentId: "agent-1",
				request: { agentName: "look-at-the-cache" },
				authority: { backendId: route.backend.id, backendGeneration: route.backend.generation },
			},
		},
		place: { kind: "no_project", path: "/owned/agent-1" },
		conversation,
	},
});
const held = { conversation: "dm-1", seq: 1 };

beforeEach(() => {
	vi.clearAllMocks();
	localStorage.clear();
	backend.route.mockResolvedValue(route);
	useComposerDrafts.setState({ drafts: new Map() });
	useWorkConversationStore.setState({ selected: null });
	useWorkNewStore.setState({
		open: true,
		attempt: null,
		started: null,
		choices: {
			projectId: null, hostId: null, provider: "codex", accountId: null, model: null,
			effort: null, permission: "inherit", name: null, reportsTo: null,
		},
	});
});
afterEach(cleanup);

const box = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: t("agents.chat.composerLabel") });
const press = () => act(async () => void fireEvent.submit(box().closest("form")!));
async function send(words: string) {
	render(<WorkNewComposer />);
	fireEvent.change(box(), { target: { value: words } });
	await press();
}
function expectFree() {
	expect(useWorkConversationStore.getState().selected).toBe("local\nagent-1");
	expect(useWorkNewStore.getState()).toMatchObject({ open: false, attempt: null });
	expect(readNewAgentAttempt()).toBeNull();
	cleanup();
	render(<WorkNewComposer />);
	expect(box().value).toBe("");
	expect(box().readOnly).toBe(false);
	fireEvent.change(box(), { target: { value: "The next task" } });
	expect(box().value).toBe("The next task");
	expect(backend.start).toHaveBeenCalledOnce();
}
function expectKept(words: string) {
	expect(useWorkConversationStore.getState().selected).toBeNull();
	expect(box().value).toBe(words);
	expect(box().readOnly).toBe(true);
	expect(readNewAgentAttempt()?.request.body).toBe(words);
}

it("opens the conversation of an agent that first asks in its terminal, and is free again", async () => {
	backend.start.mockResolvedValue(uncertain(held));
	await send("Look at the cache");
	expectFree();
});

it("lets go of a start kept in storage from before the app was closed", async () => {
	backend.start.mockRejectedValueOnce(new Error("Response lost"));
	await send("Look at the cache");
	expectKept("Look at the cache");
	// The app closes: only storage is left.
	cleanup();
	useWorkNewStore.setState({ attempt: null });
	useComposerDrafts.setState({ drafts: new Map() });
	backend.status.mockResolvedValue(uncertain(held));
	await act(async () => void render(<WorkNewComposer />));
	expectFree();
});

it("keeps the words that no conversation holds, and never sends them twice", async () => {
	backend.start.mockResolvedValue(uncertain(null));
	backend.status.mockResolvedValue(uncertain(null));
	await send("Look at the cache");
	await press();
	expectKept("Look at the cache");
	expect(screen.getByText(t("work.new.promptUncertain"))).toBeTruthy();
	expect(backend.start).toHaveBeenCalledOnce();
});

it("checks a kept start again by itself once this computer's backend is up (#4418)", async () => {
	const tell = (start: "starting" | "failed" | "up" | null) =>
		act(async () => usePreviousBackendStore.setState({ shown: { ...NO_PREVIOUS_BACKEND, start } }));
	backend.start.mockRejectedValueOnce(new Error("Response lost"));
	await send("Look at the cache");
	cleanup();
	useWorkNewStore.setState({ attempt: null });
	useComposerDrafts.setState({ drafts: new Map() });
	backend.status.mockRejectedValue(new Error("not started yet"));
	await tell("starting");
	await act(async () => void render(<WorkNewComposer />));
	expect(screen.queryByText("not started yet")).toBeNull();
	await tell("failed");
	expect(screen.getByText("not started yet")).toBeTruthy();
	backend.status.mockResolvedValue(uncertain(held));
	await tell("up");
	await tell(null);
	expectFree();
});

const other = { kind: "credential_reference", reference_id: "other", credential_generation: "other-1" };
const refused = { code: "cloud_start_refused", agentId: "agent-1", operationId: "start-1",
	executionProfile: { kind: "provider_default" }, alternative: "other" };
const proof = { kind: "cloud", refused };
const button = () => screen.queryByRole("button", { name: "Start on Research" });

async function refusedCloud(place: unknown, confirmed = false) {
	useStore.setState({ accounts: [{ id: "other", name: "Research", provider: "codex", dir: "/accounts/codex-other" }] });
	onTestFinished(() => {
		useStore.setState({ accounts: [] });
	});
	const language = currentLang();
	setLang("en");
	onTestFinished(() => setLang(language));
	const cloud = { kind: "cloud" as const, environmentId: "asenvcfg_personal" };
	// A checkout picked before the cloud stays in New's choices; the cloud never uses it.
	useWorkNewStore.setState(({ choices }) => {
		const place = { ...choices!, cloud, folderPath: "/repo" };
		return { choices: { ...place, ...withCheckout(place, { kind: "own" }) } };
	});
	const call = uncertain(held);
	const failed = call.result.receipt;
	Object.assign(failed, { state: "retry_required", recovery: { kind: "retry_required", stage: "structured_prompt_delivery",
		failed_attempt: 1, error_code: refused.code, error_detail: "<b>Try later</b>" } });
	Object.assign(failed.plan, { launch: { interactionProfile: "structured_protocol" } });
	Object.assign(failed.plan.request, { providerId: "codex", worktree: cloud, executionProfile: refused.executionProfile });
	backend.start.mockResolvedValue(call);
	backend.status.mockResolvedValue(call);
	backend.choose.mockResolvedValue(place);
	backend.discard.mockResolvedValue(true);
	if (confirmed) backend.check.mockRejectedValueOnce(privateTask(findings));
	await send("Review this");
	if (confirmed) {
		await act(async () => void fireEvent.click(screen.getByRole("button", { name: "Send anyway" })));
		await vi.waitFor(() => expect(button()).toBeTruthy());
	}
	expectKept("Review this");
	expect(document.body.textContent).toContain("Codex Cloud didn't start this task. Codex said: “<b>Try later</b>”");
	expect(document.querySelector("b")).toBeNull();
	expect(backend.start).toHaveBeenCalledOnce();
	return failed;
}

it.each([{}, { ...proof, refused: { ...refused, alternative: undefined } }])(
	"offers no other login without both room and proof (%j)", async (place) => {
		await refusedCloud(place);
		expect(button()).toBeNull();
	},
);

it.each([false, true])("restores a refusal, ends its agent and starts once on the named login in its own environment (confirmed %s)", async (confirmed) => {
	const failed = await refusedCloud(proof, confirmed);
	expect(button()).toBeTruthy();
	const key = hereKey(readNewAgentAttempt()!.request.requestId);
	cleanup();
	useWorkNewStore.setState({ attempt: null });
	useComposerDrafts.setState({ drafts: new Map() });
	await act(async () => void render(<WorkNewComposer />));
	const action = button()!;
	expect(action).toBeTruthy();
	const cloud = { kind: "cloud", environmentId: "asenvcfg_research" };
	backend.choose.mockImplementation(async ({ idempotencyKey, note }) => {
		if (idempotencyKey !== key) return proof;
		if (confirmed && note !== undefined) throw privateTask(findings);
		return cloud;
	});
	backend.start.mockImplementation(async (body) => {
		expect("confirmedPromptDigest" in body).toBe(confirmed);
		expect(backend.discard).toHaveBeenCalledWith("start-1");
		return { ...uncertain(held), result: { ...uncertain(held).result, receipt: { ...failed, state: "succeeded",
			recovery: { kind: "none" }, plan: { ...failed.plan, request: { ...failed.plan.request, ...body } } } } };
	});
	await act(async () => { fireEvent.click(action); fireEvent.click(action); });
	await vi.waitFor(() => expect(readNewAgentAttempt()).toBeNull());
	expect(backend.start).toHaveBeenCalledTimes(2);
	expect(backend.discard).toHaveBeenCalledOnce();
	expect(backend.choose).toHaveBeenCalledWith(
		expect.objectContaining({ idempotencyKey: key, accountFixed: true, executionProfile: other }),
	);
	expect(backend.choose.mock.lastCall?.[0]).not.toMatchObject({ idempotencyKey: key });
	expect(backend.start.mock.lastCall?.[0]).toMatchObject({ idempotencyKey: key, executionProfile: other, worktree: cloud });
	expect(readNewAgentAttempt()).toBeNull();
});

it("starts nothing when another message invalidates the proof", async () => {
	await refusedCloud(proof);
	const cloud = { kind: "cloud", environmentId: "asenvcfg_research" };
	backend.choose.mockResolvedValueOnce(proof).mockResolvedValueOnce(cloud).mockResolvedValue({ kind: "cloud" });
	await act(async () => void fireEvent.click(button()!));
	expect(backend.discard).toHaveBeenCalledOnce();
	expect(backend.start).toHaveBeenCalledOnce();
	expect(document.body.textContent).toContain(t("work.place.sentAgain", { cloud: "Codex Cloud" }));
});

/** The task's words stay, and nothing locks New's choices any more. */
function expectReleased() {
	expect(readNewAgentAttempt()).toBeNull();
	expect(useWorkNewStore.getState().attempt).toBeNull();
	expect(document.body.textContent).toContain("Review this");
}

it("frees New and never falls back here when the chosen login has no proven cloud environment", async () => {
	await refusedCloud(proof);
	const asked = readNewAgentAttempt()!.request.requestId;
	backend.choose.mockImplementation(async ({ idempotencyKey }) => idempotencyKey === asked ? proof : { kind: "here", why: { reason: "unused" } });
	await act(async () => void fireEvent.click(button()!));
	expect(backend.discard).toHaveBeenCalledOnce();
	expect(backend.start).toHaveBeenCalledOnce();
	expect(document.body.textContent).toContain("Codex Cloud didn't start this task. Codex said: “<b>Try later</b>” This task can't start on Research right now either. Choose another account, or where it runs, in Run settings.");
	expectReleased();
	expect(button()).toBeNull();
});

it("frees New if the other login no longer has room", async () => {
	await refusedCloud(proof);
	backend.choose.mockResolvedValue({ ...proof, refused: { ...refused, alternative: undefined } });
	await act(async () => void fireEvent.click(button()!));
	expect(backend.discard).toHaveBeenCalledOnce();
	expect(backend.start).toHaveBeenCalledOnce();
	expect(button()).toBeNull();
	expect(document.body.textContent).toContain("Codex Cloud didn't start this task. Codex said: “<b>Try later</b>” This task can't start on Research right now either. Choose another account, or where it runs, in Run settings.");
	expectReleased();
});

it("does not end the agent if the proof has gone before the press", async () => {
	await refusedCloud(proof);
	backend.choose.mockResolvedValue({ kind: "cloud" });
	await act(async () => void fireEvent.click(button()!));
	expect(backend.discard).not.toHaveBeenCalled();
	expect(backend.start).toHaveBeenCalledOnce();
	expect(document.body.textContent).toContain(t("work.place.sentAgain", { cloud: "Codex Cloud" }));
});

const findings = [
	{ kind: "home_path", line: 1 }, { kind: "email", line: 2 }, { kind: "login", line: 3 },
	{ kind: "private_host", line: 4 }, { kind: "key", line: 5 },
];
const words = "/home/lunarbird/src\nbird@example.com\nMoonlight\nbird.lan\n$TOKEN";
const privateTask = (items: unknown) => new DureBackendRequestError("cloud_task_private", "Raw message", {
	kind: "operation", disposition: "terminal",
}, { findings: items });
const chosenCloud = { kind: "cloud", environmentId: "asenvcfg_saved" } as const;

async function askAboutTask(possible: boolean, items: unknown = findings) {
	const lang = currentLang();
	setLang("en");
	onTestFinished(() => setLang(lang));
	useWorkNewStore.setState(({ choices }) => ({
		choices: { ...choices!, placeChosen: true, folderPath: "/repo",
			...(possible ? { cloudIfPossible: true } : { cloud: chosenCloud }) },
	}));
	const ask = possible ? backend.choose : backend.check;
	ask.mockRejectedValueOnce(privateTask(items));
	await send(words);
	expect(readNewAgentAttempt()).toBeNull();
	expect(useWorkNewStore.getState().attempt).toBeNull();
	expect(backend.start).not.toHaveBeenCalled();
	expect(box().value).toBe(words);
	expect(box().readOnly).toBe(false);
	expect(document.body.textContent).not.toContain("Raw message");
	return ask;
}

it.each([true, false])("asks in New and sends once even on a double press (if possible %s)", async (possible) => {
	const ask = await askAboutTask(possible);
	const line = screen.getByText(/Codex Cloud would see/);
	expect(line.textContent).toContain("a home folder path (line 1), an email address (line 2), a Dure login (line 3), and 2 more");
	expect(line.textContent).not.toContain("lunarbird");
	expect(line.textContent).not.toContain("example.com");
	const here = screen.getByRole("button", { name: "Start here" });
	const send = screen.getByRole("button", { name: "Send anyway" });
	expect(here.compareDocumentPosition(send) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
	fireEvent.keyDown(send, { key: "Escape" });
	expect(backend.start).not.toHaveBeenCalled();
	if (possible) backend.choose.mockResolvedValueOnce({ ...chosenCloud, executionProfile: other });
	backend.start.mockRejectedValueOnce(new Error("Response lost"));
	await act(async () => { fireEvent.click(send); fireEvent.click(send); });
	await vi.waitFor(() => expect(backend.start).toHaveBeenCalledOnce());
	expect(ask).toHaveBeenCalledTimes(possible ? 2 : 1);
	if (possible) expect(ask.mock.calls[1][0]).not.toHaveProperty("note");
	expect(backend.start.mock.calls[0][0]).toMatchObject({
		note: words, worktree: chosenCloud, confirmedPromptDigest: expect.stringMatching(/^sha256:/),
		executionProfile: possible ? other : refused.executionProfile,
	});
	expectKept(words);
});

it("can edit a finding, ask again and start here once without the saved cloud choice", async () => {
	const ask = await askAboutTask(true, findings.slice(0, 1));
	const here = () => screen.queryByRole("button", { name: "Start here" });
	expect(here()).toBeTruthy();
	const edited = `${words}!`;
	fireEvent.change(box(), { target: { value: edited } });
	expect(here()).toBeNull();
	ask.mockRejectedValueOnce(privateTask(findings));
	await press();
	expect(ask.mock.calls[1][0].note).toBe(edited);
	backend.start.mockResolvedValueOnce(uncertain(held));
	await act(async () => void fireEvent.click(here()!));
	expect(ask).toHaveBeenCalledTimes(2);
	expect(backend.start).toHaveBeenCalledOnce();
	const body = backend.start.mock.calls[0][0];
	expect(body.note).toBe(edited);
	expect(body.worktree).toBeUndefined();
	expect(body).not.toHaveProperty("confirmedPromptDigest");
	expectFree();
});

it.each([{ folderPath: "/other" }, { projectId: "cedar" }])("drops the question when the project changes (%j)", async (change) => {
	await askAboutTask(true);
	expect(screen.getByRole("button", { name: "Send anyway" })).toBeTruthy();
	act(() => useWorkNewStore.setState(({ choices }) => ({ choices: { ...choices!, ...change } })));
	expect(screen.queryByText(/Codex Cloud would see/)).toBeNull();
	expect(screen.queryByRole("button", { name: "Send anyway" })).toBeNull();
	expect(backend.start).not.toHaveBeenCalled();
	expect(box().value).toBe(words);
});

it.each([{ kind: "untrusted", line: 4 }, { kind: "email", line: 0 }, null])(
	"omits the entire list if a finding is invalid (%j)", async (bad) => {
		await askAboutTask(false, [...findings, bad]);
		const line = screen.getByText(/Codex Cloud would see/);
		expect(line.textContent).not.toMatch(/untrusted|line 1|more/);
		expect(screen.getByRole("button", { name: "Send anyway" })).toBeTruthy();
	},
);
