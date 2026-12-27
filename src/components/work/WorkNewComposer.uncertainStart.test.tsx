// @vitest-environment jsdom
// New's box with its real start (#4292): what a start whose agent hasn't
// confirmed the message leaves in it.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { NO_PREVIOUS_BACKEND, usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { readNewAgentAttempt } from "@/lib/work/newAgentAttempt";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { WorkNewComposer } from "./WorkNewComposer";

const backend = vi.hoisted(() => ({ start: vi.fn(), status: vi.fn(), route: vi.fn() }));
vi.mock("./useWorkNew", async () => {
	const { useWorkNewStore } = await import("@/lib/work/workNewStore");
	return {
		useWorkNew: () => ({ ...useWorkNewStore(), projects: [], hosts: [], conversations: { rows: [] }, show: vi.fn() }),
	};
});
vi.mock("./useNewAgentName", () => ({ useNewAgentName: () => "Look at the cache" }));
vi.mock("./useWorkConversations", () => ({ useRowName: () => "" }));
vi.mock("./WorkNewRunLine", () => ({ WorkNewRunLine: ({ error }: { error?: string }) => <span>{error}</span> }));
vi.mock("./WorkNewRecovery", () => ({ WorkNewRecovery: () => null }));
vi.mock("@/components/ssh/SshHostDialogs", () => ({ AddSshHostDialog: () => null, AddRemoteProjectDialog: () => null }));
vi.mock("@/components/agents/quickDispatch/QuickDispatchFolderDialog", () => ({ QuickDispatchFolderDialog: () => null }));
vi.mock("@/lib/spaces/projectAdd", () => ({ inspectLocalProject: vi.fn() }));
vi.mock("@/lib/agents/projectBackend", () => ({ resolveProjectBackend: backend.route }));
vi.mock("@/lib/agents/agentRuntimeCredentialSwitch", () => ({
	resolveAgentRuntimeCredentialPreparation: () => async () => ({ kind: "provider_default" }),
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
