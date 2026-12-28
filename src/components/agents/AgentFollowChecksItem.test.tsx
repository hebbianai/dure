// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AgentContextMenu } from "@/components/agents/AgentContextMenu";
import { currentLang, setLang, t } from "@/lib/i18n";
import * as runs from "@/lib/ipc/dureRunLaunch";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const mocks = vi.hoisted(() => ({
	get: vi.fn(), set: vi.fn(), awake: vi.fn(), status: vi.fn(), list: vi.fn(), toast: vi.fn(), error: vi.fn(),
}));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<object>()), showToast: mocks.toast, showErrorToast: mocks.error,
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
	...(await original<object>()),
	invoke: async (_command: string, args: { operation?: string } = {}) => {
		if (args.operation === "agent_runtime.follow_checks.get") return mocks.get(args);
		if (args.operation === "agent_runtime.follow_checks.set") return mocks.set(args);
		if (args.operation === "agent_runtime.keep_awake.get") return mocks.awake(args);
		if (args.operation === "agent_spawn.status") return mocks.status(args);
		if (args.operation === "agent_spawn.list") return mocks.list(args);
	},
}));

const agent = managedAgentFixture({
	id: "agent-orbit", name: "Orbit", branch: "agent/orbit",
	canonicalSpawn: { schemaVersion: 1, backendProfileId: "local", operationId: "run-orbit" },
});
const authority = testDureBackendRouteAuthority("local-backend", "generation-7");
const instance = {
	schemaVersion: 1, canonicalPath: agent.worktreePath, gitCommonDir: "/repo/.git",
	gitDir: "/repo/.git/worktrees/orbit", instanceToken: `dwt1_${"a".repeat(32)}`,
};
const checkout = { kind: "existing_checkout", instance, branch: agent.branch, base_commit_sha: "b".repeat(40) };
function launch(worktree: { kind: string }, route = authority) {
	const workspaceId = "workspace-orbit";
	const operationId = "run-orbit";
	return answer({ receipt: {
		schemaVersion: 1, operationId,
		plan: {
			operationId, workspaceId, agentId: agent.id, authority: { backendId: route.backend.id },
			launch: { interactionProfile: "structured_protocol" },
			request: { agentName: agent.name, providerId: agent.provider, worktree },
		},
		...(worktree.kind === "existing_checkout" && { checkoutRegistration: { instance } }),
		completed: [{ stage: "worktree", attempt: 1, evidence: {
			stage: "worktree", workspace_id: workspaceId, disposition: "adopted_existing",
		} }],
	} }, route);
}
function answer(fields: object, route = authority) {
	return {
		schemaVersion: 1, backendId: route.backend.id, backendGeneration: route.backend.generation,
		routeAuthority: route, result: { schemaVersion: 1, agentId: agent.id, ...fields },
	};
}
const language = currentLang();
const on = "Follow its pull request";
const off = "Stop following its pull request";
const entry = (name: string) => screen.queryByRole("menuitem", { name });
function menu(target: typeof agent) {
	return (
		<AgentContextMenu agent={target} presentFork={() => {}}>
			<button type="button">Orbit</button>
		</AgentContextMenu>
	);
}
async function open(target = agent, server?: string) {
	cleanup();
	useStore.setState({ agents: [target], projects: [{
		id: agent.projectId, name: "Orbit", path: "/orbit", isRepo: true,
		...(server ? { kind: "ssh", sshHostId: server } : { kind: "local" }),
	}] });
	const view = render(menu(target));
	await act(async () => fireEvent.contextMenu(screen.getByRole("button", { name: "Orbit" })));
	return view;
}
async function choose(name: string) {
	await act(async () => fireEvent.click(screen.getByRole("menuitem", { name })));
}

beforeEach(() => {
	setLang("en");
	mocks.get.mockResolvedValue(answer({ followChecks: false }));
	mocks.awake.mockResolvedValue(answer({ keepAwake: false }));
	mocks.status.mockResolvedValue(launch(checkout));
});
afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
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

it.each(["", "(detached)"])("shows nothing while it asks for an agent without a branch (%s)", async (branch) => {
	mocks.get.mockReturnValue(new Promise(() => {}));
	await open({ ...agent, branch });
	expect(mocks.get).toHaveBeenCalledOnce();
	expect(entry(on)).toBeNull();
	expect(entry(off)).toBeNull();
});

it.each(["", "(detached)"])("hides the choice without an attached branch (%s)", async (branch) => {
	await open();
	expect(entry(on)).toBeTruthy();
	await open({ ...agent, branch });
	expect(entry(t("agents.keepAwake.on"))).toBeTruthy();
	expect(entry(on)).toBeNull();
	expect(entry(off)).toBeNull();
});

it("does not treat a branch borrowed from another workspace as this Run's", async () => {
	const read = vi.spyOn(runs, "readRunLaunch");
	mocks.status.mockResolvedValue(launch({ kind: "existing_workspace" }));
	await open();
	expect(read).toHaveBeenCalledWith(authority, agent.id, "run-orbit");
	expect(entry(on)).toBeNull();
});

it.each(["existing checkout", "server", "missing canonical spawn", "cloud"])(
	"keeps the %s menu stable across a record replacement", async (kind) => {
		const remote = kind === "server";
		const route = remote ? testDureBackendRouteAuthority("remote", "generation-1", "garden") : authority;
		const target = managedAgentFixture({
			...agent,
			canonicalSpawn: kind === "missing canonical spawn" ? undefined : {
				schemaVersion: 1, backendProfileId: route.profileId, operationId: "run-orbit",
			},
			...(remote && {
				sessionKind: "ssh",
				runtimeBinding: {
					schemaVersion: 1, runtime: "hmux_managed_v1", source: "ssh", hostId: "garden", backendProfileId: "garden",
					sessionId: agent.sessionId, workspaceId: "workspace-orbit", createIdempotencyKey: "create-orbit", commandBridgeNonce: "nonce",
				},
			}),
		});
		mocks.get.mockResolvedValue(answer({ followChecks: false }, route));
		mocks.awake.mockResolvedValue(answer({ keepAwake: false }, route));
		mocks.status.mockResolvedValue(launch(kind === "cloud" ? { kind: "cloud" } : checkout, route));
		mocks.list.mockResolvedValue(answer({ runs: [{ agentId: target.id, operationId: "run-orbit" }] }, route));
		const view = await open(target, remote ? "garden" : undefined);
		expect(mocks.get).toHaveBeenCalledWith(expect.objectContaining({ route: { kind: "selected", profileId: route.profileId } }));
		expect(mocks.status).toHaveBeenCalledWith({
			operation: "agent_spawn.status", body: { schemaVersion: 1, operationId: "run-orbit" }, route: { kind: "exact", authority: route },
		});
		if (!target.canonicalSpawn) expect(mocks.list).toHaveBeenCalledWith({
			operation: "agent_spawn.list", body: { schemaVersion: 1, selector: agent.id }, route: { kind: "exact", authority: route },
		});
		else expect(mocks.list).not.toHaveBeenCalled();
		expect(Boolean(entry(on))).toBe(kind !== "cloud");
		mocks.get.mockRejectedValue(new Error("offline"));
		mocks.awake.mockRejectedValue(new Error("offline"));
		await act(async () => {
			const updated = { ...target, name: "Nova", started: true };
			useStore.setState({ agents: [updated] });
			view.rerender(menu(updated));
		});
		expect(mocks.get).toHaveBeenCalledOnce();
		expect(mocks.awake).toHaveBeenCalledOnce();
		expect(entry(t("agents.keepAwake.on"))).toBeTruthy();
		expect(Boolean(entry(on))).toBe(kind !== "cloud");
		if (remote) {
			mocks.set.mockResolvedValue(answer({ followChecks: true }, route));
			await choose(on);
			expect(mocks.set).toHaveBeenCalledWith(expect.objectContaining({ route: { kind: "exact", authority: route } }));
		}
	},
);

it("can stop following after the agent moved to a project without a branch", async () => {
	mocks.get.mockResolvedValue(answer({ followChecks: true }));
	mocks.set.mockResolvedValue(answer({ followChecks: false }));
	await open({ ...agent, branch: "" });
	expect(entry(off)).toBeTruthy();
	expect(mocks.status).not.toHaveBeenCalled();
	await choose(off);
	expect(mocks.set).toHaveBeenCalledWith(expect.objectContaining({
		body: { schemaVersion: 1, agentId: agent.id, followChecks: false },
	}));
});

it("uses the Korean menu term and retry instruction on a failed write", async () => {
	setLang("ko");
	mocks.set.mockRejectedValue({ code: "offline" });
	await open();
	await choose(t("agents.followChecks.on"));
	expect(mocks.error).toHaveBeenCalledWith(expect.stringMatching(/지켜보기.*다시 시도하세요\.$/));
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

it("explains why an agent cannot follow its branch", async () => {
	mocks.set.mockRejectedValue({ code: "agent_follow_checks_no_branch" });
	await open({ ...agent, branch: "trunk" });
	await choose(on);
	expect(mocks.error).toHaveBeenCalledWith("Orbit has no branch of its own to follow.");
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
	await open({ ...agent, name: "Nova" });
	expect(entry(on)).toBeNull();
	await open({ ...agent, branch: "agent/new" });
	expect(entry(on)).toBeTruthy();
	await open();
	expect(entry(on)).toBeTruthy();
	await choose(on);
	const newer = testDureBackendRouteAuthority(authority.backend.id, "generation-8");
	mocks.get.mockResolvedValue(answer({ followChecks: false }, newer));
	mocks.status.mockResolvedValue(launch(checkout, newer));
	await open();
	expect(entry(on)).toBeTruthy();
});

it.each([true, false])("uses the backend's branch decision (%s) without guessing from the launch", async (canFollow) => {
	mocks.get.mockResolvedValue(answer({ followChecks: false, canFollow }));
	await open({ ...agent, branch: canFollow ? "" : agent.branch });
	expect(Boolean(entry(on))).toBe(canFollow);
	expect(mocks.status).not.toHaveBeenCalled();
	expect(mocks.list).not.toHaveBeenCalled();
});
