// @vitest-environment jsdom
// New's box with its real start (#4292): what a start whose agent hasn't
// confirmed the message leaves in it.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, onTestFinished, vi } from "vitest";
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

const backend = vi.hoisted(() => ({ start: vi.fn(), status: vi.fn(), route: vi.fn(), choose: vi.fn(), discard: vi.fn() }));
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
	checkCloudTask: async () => {},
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

async function refusedCloud(place: unknown) {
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
	await send("Review this");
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

it("restores a refusal, ends its agent and starts once on the named login in its own environment", async () => {
	const failed = await refusedCloud(proof);
	expect(button()).toBeTruthy();
	const key = hereKey(readNewAgentAttempt()!.request.requestId);
	cleanup();
	useWorkNewStore.setState({ attempt: null });
	useComposerDrafts.setState({ drafts: new Map() });
	await act(async () => void render(<WorkNewComposer />));
	const action = button()!;
	expect(action).toBeTruthy();
	const cloud = { kind: "cloud", environmentId: "asenvcfg_research" };
	backend.choose.mockImplementation(async ({ idempotencyKey }) => idempotencyKey === key ? cloud : proof);
	backend.start.mockImplementation(async (body) => {
		expect(backend.discard).toHaveBeenCalledWith("start-1");
		return { ...uncertain(held), result: { ...uncertain(held).result, receipt: { ...failed, state: "succeeded",
			recovery: { kind: "none" }, plan: { ...failed.plan, request: { ...failed.plan.request, ...body } } } } };
	});
	await act(async () => { fireEvent.click(action); fireEvent.click(action); });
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
