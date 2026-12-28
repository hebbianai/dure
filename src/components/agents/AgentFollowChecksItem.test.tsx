// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AgentContextMenu } from "@/components/agents/AgentContextMenu";
import { currentLang, setLang, t } from "@/lib/i18n";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const mocks = vi.hoisted(() => ({
	get: vi.fn(), set: vi.fn(), launch: vi.fn(), toast: vi.fn(), error: vi.fn(),
}));
vi.mock("@/lib/ipc/dureRunLaunch", async (original) => ({
	...(await original<object>()), readRunLaunch: mocks.launch,
}));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<object>()), showToast: mocks.toast, showErrorToast: mocks.error,
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
	...(await original<object>()),
	invoke: async (_command: string, args: { operation?: string } = {}) => {
		if (args.operation === "agent_runtime.follow_checks.get") return mocks.get(args);
		if (args.operation === "agent_runtime.follow_checks.set") return mocks.set(args);
		if (args.operation === "agent_runtime.keep_awake.get") return answer({ keepAwake: false });
	},
}));

const agent = managedAgentFixture({
	id: "agent-orbit", name: "Orbit", branch: "agent/orbit",
	canonicalSpawn: { schemaVersion: 1, backendProfileId: "local", operationId: "run-orbit" },
});
const authority = testDureBackendRouteAuthority("local-backend", "generation-7");
function answer(fields: object) {
	return {
		schemaVersion: 1, backendId: authority.backend.id, backendGeneration: authority.backend.generation,
		routeAuthority: authority, result: { schemaVersion: 1, agentId: agent.id, ...fields },
	};
}
const language = currentLang();
const on = "Follow its pull request";
const off = "Stop following its pull request";
const entry = (name: string) => screen.queryByRole("menuitem", { name });
async function open(target = agent) {
	cleanup();
	useStore.setState({ agents: [target], projects: [{ id: agent.projectId, name: "Orbit", kind: "local", path: "/orbit", isRepo: true }] });
	render(
		<AgentContextMenu agent={target} presentFork={() => {}}>
			<button type="button">Orbit</button>
		</AgentContextMenu>,
	);
	await act(async () => fireEvent.contextMenu(screen.getByRole("button", { name: "Orbit" })));
}
async function choose(name: string) {
	await act(async () => fireEvent.click(screen.getByRole("menuitem", { name })));
}

beforeEach(() => {
	setLang("en");
	mocks.get.mockResolvedValue(answer({ followChecks: false }));
	mocks.launch.mockResolvedValue({ worktree: { kind: "dedicated", branch: agent.branch } });
});
afterEach(() => {
	cleanup();
	vi.resetAllMocks();
	setLang(language);
});

it("reads on opening and enables next to Keep awake on the answering generation", async () => {
	mocks.set.mockResolvedValue(answer({ followChecks: true }));
	await open();
	expect(mocks.get).toHaveBeenCalledWith({
		operation: "agent_runtime.follow_checks.get",
		route: { kind: "selected", profileId: "local" },
		body: { schemaVersion: 1, agentId: agent.id },
	});
	expect(entry(on)).toBeTruthy();
	expect(entry(t("agents.keepAwake.on"))?.nextElementSibling).toBe(entry(on));
	await choose(on);
	expect(mocks.set).toHaveBeenCalledWith({
		operation: "agent_runtime.follow_checks.set",
		route: { kind: "exact", authority },
		body: { schemaVersion: 1, agentId: agent.id, followChecks: true },
	});
	expect(mocks.toast).toHaveBeenCalledWith("Dure will tell Orbit when a check fails on its pull request.");
	expect(mocks.error).not.toHaveBeenCalled();
});

it("reads again after a CLI change and stops without an enabling toast", async () => {
	await open();
	expect(entry(on)).toBeTruthy();
	mocks.get.mockResolvedValue(answer({ followChecks: true }));
	mocks.set.mockResolvedValue(answer({ followChecks: false }));
	await open();
	expect(mocks.get).toHaveBeenCalledTimes(2);
	await choose(off);
	expect(mocks.set).toHaveBeenCalledWith(expect.objectContaining({
		body: { schemaVersion: 1, agentId: agent.id, followChecks: false },
		route: { kind: "exact", authority },
	}));
	expect(mocks.toast).not.toHaveBeenCalled();
	expect(mocks.error).not.toHaveBeenCalled();
});

it("cannot be selected while reading", async () => {
	mocks.get.mockReturnValue(new Promise(() => {}));
	await open();
	expect(entry(on)?.getAttribute("aria-disabled")).toBe("true");
	await choose(on);
	expect(mocks.set).not.toHaveBeenCalled();
});

it.each(["backend_transport_capability_missing", "agent_follow_checks_no_branch"])(
	"removes the pending entry on %s", async (code) => {
		mocks.get.mockRejectedValue({ code });
		await open();
		expect(mocks.get).toHaveBeenCalledOnce();
		expect(entry(on)).toBeNull();
		expect(entry(off)).toBeNull();
		expect(mocks.error).not.toHaveBeenCalled();
	},
);

it.each(["", "(detached)"])("hides the choice without an attached branch (%s)", async (branch) => {
	await open();
	expect(entry(on)).toBeTruthy();
	await open({ ...agent, branch });
	expect(entry(t("agents.keepAwake.on"))).toBeTruthy();
	expect(entry(on)).toBeNull();
	expect(entry(off)).toBeNull();
});

it("does not treat a branch borrowed from another workspace as this Run's", async () => {
	mocks.launch.mockResolvedValue({ worktree: { kind: "existing_workspace" } });
	await open();
	expect(mocks.launch).toHaveBeenCalledWith(authority, agent.id, "run-orbit");
	expect(entry(on)).toBeNull();
});

it("rejects another agent's answer on the same branch", async () => {
	mocks.get.mockResolvedValue(answer({ agentId: "agent-other", followChecks: true }));
	await open();
	expect(mocks.get).toHaveBeenCalledOnce();
	expect(entry(off)).toBeNull();
	expect(entry(on)).toBeNull();
});

it("rejects the same agent ID answered by a different profile", async () => {
	mocks.get.mockResolvedValue({
		...answer({ followChecks: true }),
		routeAuthority: testDureBackendRouteAuthority(authority.backend.id, authority.backend.generation, "another"),
	});
	await open();
	expect(mocks.get).toHaveBeenCalledOnce();
	expect(entry(off)).toBeNull();
	expect(entry(on)).toBeNull();
});

it("reports an unsaved choice without promising notifications", async () => {
	mocks.set.mockRejectedValue({ code: "offline" });
	await open();
	await choose(on);
	expect(mocks.error).toHaveBeenCalledWith(t("agents.followChecks.failed", { name: agent.name }));
	expect(mocks.toast).not.toHaveBeenCalled();
});

it("hides a branch the backend refused to follow when the menu reopens", async () => {
	mocks.set.mockRejectedValue({ code: "agent_follow_checks_no_branch" });
	await open();
	await choose(on);
	expect(mocks.error).toHaveBeenCalledOnce();
	await open();
	expect(entry(on)).toBeNull();
	expect(entry(off)).toBeNull();
});
