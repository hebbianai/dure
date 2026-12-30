/**
 * Starting an agent because somebody pressed start on their phone.
 *
 * The decision and its refusals live in [`answerHubStartAgent`]; this hook
 * supplies only the parts that need a running window — the store's view of
 * seats, the dock, and the spawn saga.
 *
 * # Only the main window — and here that is correctness
 *
 * Every window hears the event. For the read round trips, several answers are
 * merely wasteful: the first to arrive settles the trip and the rest are
 * discarded. This one *writes*. Two windows answering means two sagas, two
 * worktrees, and two agents from one press, and the round trip discarding the
 * second reply does not undo the second agent.
 *
 * # Why a ref, not a dependency
 *
 * Spaces and folders change while somebody works. Listing them as effect
 * dependencies would tear down and re-register the listener on each change,
 * and a press that arrived in the gap would go unanswered — which the phone
 * cannot tell apart from an agent that failed to start.
 */

import { listen } from "@tauri-apps/api/event";
import { useEffect, useMemo, useRef } from "react";
import { canLaunchProvider, isActiveProvider, launchPlatform } from "@/lib/agents/providerCatalog";
import {
	loadRepoBranchState,
	type RepoBranchState,
} from "@/lib/agents/repoBranchLoad";
import {
	projectLaunchCapabilities,
	seatOfLaunchTarget,
} from "@/lib/hub/launchOffer";
import {
	answerHubStartAgent,
	type HubStartAgentDispatch,
	type StartAgentPlan,
	type StartAgentSeat,
	StartAgentStillRunningError,
} from "@/lib/hub/startAgentBridge";
import { t } from "@/lib/i18n";
import { spawnJournal } from "@/lib/ipc/spawn";
import { hubStartAgentResult } from "@/lib/ipc/system";
import {
	agentNamedWorktree,
	planNamedAgentWorktree,
	planWorktree,
	worktreePlanRefusal,
} from "@/lib/scm/worktrees/worktreePlan";
import { spawnFailureMessage } from "@/lib/sessions/launch/spawnFailure";
import {
	artifactIdFromReceipt,
	defaultAgentName,
	runSpawnSagaFromCli,
} from "@/lib/sessions/launch/spawnSaga";
import { ensureProviderLaunchDefaultsProjection } from "@/lib/settings/providerLaunchDefaults";
import { paneHmuxSessionId } from "@/lib/spaces/hmuxSessionIdentity";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";
import type { Project, Provider } from "@/types";

/** How long to wait for a space to mount before calling it unavailable. */
const REVEAL_DEADLINE_MS = 5_000;
const REVEAL_POLL_MS = 50;

const SAGA_WATCH_POLL_MS = 200;

/** A saga that has stopped moving, whichever way it went. */
const TERMINAL_SAGA_STATES = new Set([
	"succeeded",
	"failed",
	"compensated",
	"manual_intervention_required",
]);

/**
 * Bring a space up far enough to receive a pane.
 *
 * The desk keeps only as many spaces mounted as the machine can afford, so the
 * one somebody picked on their phone may have no dock at all. Making it active
 * is what mounts it. Nothing happens when it is already mounted — the desk
 * should not jump to another space just because a pane was added to one that
 * was already there.
 */
async function revealSpace(spaceId: string): Promise<boolean> {
	if (getDockview(spaceId)) return true;
	const store = useStore.getState();
	if (!store.desktops.some((space) => space.id === spaceId)) return false;
	// A start from the phone needs the Space's Dockview, not the person's
	// attention: the desk stays on whatever view it shows.
	store.setActiveSpace(spaceId, "mount");
	const deadline = Date.now() + REVEAL_DEADLINE_MS;
	while (Date.now() < deadline) {
		await new Promise((resolve) => setTimeout(resolve, REVEAL_POLL_MS));
		if (getDockview(spaceId)) return true;
	}
	return false;
}

/**
 * The receipt once it has stopped moving.
 *
 * Wait for the runner before reading, since it may be resuming an old failure.
 * Both waits end at the plan's `answerBy`, inside the hub's deadline, so the
 * phone hears `still_starting` while the durable run continues and can retry
 * the same press.
 */
async function settledReceipt(
	receiptId: string,
	isRunning: () => boolean,
	answerBy: number,
) {
	while (true) {
		if (!isRunning()) {
			const receipt = await spawnJournal.receipt(receiptId);
			if (TERMINAL_SAGA_STATES.has(receipt.state)) return receipt;
		}
		if (Date.now() >= answerBy) throw new StartAgentStillRunningError();
		await new Promise((resolve) => setTimeout(resolve, SAGA_WATCH_POLL_MS));
	}
}

/** Why a typed branch cannot be used, as one sentence about that branch. */
function branchRefusal(
	blocker: NonNullable<ReturnType<typeof planWorktree>["blocker"]>,
	branch: string,
): string {
	switch (blocker.kind) {
		case "branch-in-main-worktree":
			return t("sessions.hubStartAgent.branchInMainWorktree", { branch });
		case "worktree-path-taken":
		case "existing-worktree-requires-explicit-selection":
			return t("sessions.hubStartAgent.branchHasWorktree", { branch });
		default:
			return t("sessions.hubStartAgent.branchUnusable", { branch });
	}
}

/**
 * The agent's name and the plan of the worktree named after it, for a start
 * without a typed branch.
 *
 * The name travels with the plan because the folder and the branch come from
 * it. A folder another worktree holds is planned all the same, where the planner
 * would reuse that worktree: the saga looks at the folder before it makes
 * anything and refuses a taken one, and one deleted by hand is made again.
 */
function agentNamedPlan(
	project: Project,
	provider: Provider,
	state: RepoBranchState,
): Record<string, unknown> {
	const name = defaultAgentName(
		useStore.getState().agents,
		project,
		provider,
	);
	const refusal = worktreePlanRefusal(
		planNamedAgentWorktree({
			repoPath: project.path,
			agentName: name,
			...state,
		}),
	);
	if (refusal) throw new Error(refusal);
	const named = agentNamedWorktree(project.path, name);
	return {
		name,
		worktreePlan: {
			...named,
			action: state.branches.some((one) => one.name === named.branch)
				? "checkout-existing-branch"
				: "create-new-branch",
		},
	};
}

/**
 * What the saga request says about the worktree of a phone start.
 *
 * Runs the desk's own planner rather than deriving a path here. The planner is
 * what knows that `agent/refactor-auth` lives in `.worktrees/refactor-auth`,
 * that an existing branch is checked out rather than created, and that a path
 * another worktree already holds is a collision — three facts a second
 * derivation would get subtly wrong, and the disagreement would only show up
 * as a saga that fails on a repository somebody has been working in.
 *
 * Nothing typed means the desk names the agent and its branch.
 */
async function worktreePlanFor(
	plan: StartAgentPlan,
): Promise<Record<string, unknown>> {
	if (!plan.useWorktree) return {};
	const store = useStore.getState();
	const project = store.projects.find((one) => one.id === plan.projectId);
	if (!project) return {};
	const state = await loadRepoBranchState(project, store.sshHosts);
	if (!plan.branch)
		return agentNamedPlan(project, plan.kindId as Provider, state);
	const planned = planWorktree({
		repoPath: project.path,
		agentName: plan.branch,
		branch: plan.branch,
		mode: state.branches.some((one) => one.name === plan.branch)
			? "existing-branch"
			: "new-branch",
		branches: state.branches,
		worktrees: state.worktrees,
	});
	// The planner knows three outcomes; the saga's request contract accepts two.
	// Passing the third through would be rejected deep inside the saga as
	// `invalid_request`, which reaches the phone as a code nobody can act on —
	// so the reason is said here, where it is still a sentence about a branch.
	if (planned.blocker)
		throw new Error(branchRefusal(planned.blocker, plan.branch));
	if (planned.action === "adopt-worktree") {
		throw new Error(
			t("sessions.hubStartAgent.branchHasWorktree", { branch: planned.branch }),
		);
	}
	return {
		worktreePlan: {
			branch: planned.branch,
			worktreePath: planned.worktreePath,
			action: planned.action,
			...(planned.baseRef ? { baseRef: planned.baseRef } : {}),
			...(planned.worktreeRoot ? { worktreeRoot: planned.worktreeRoot } : {}),
		},
	};
}

/**
 * The journaled saga of this press.
 *
 * The phone's name for the press is the key: a retry lands on the same receipt
 * and the resume path finishes the run already in flight, while a second press
 * carries a new name and is a second agent, which is what was asked. A retry
 * is recognised before anything is planned, because the first run may already
 * hold the worktree a second plan would call taken.
 */
async function sagaOfPress(plan: StartAgentPlan): Promise<string> {
	const key = `hub-start:${plan.actionId}`;
	const begun = await spawnJournal.findByIdempotencyKey(key);
	if (begun) return begun.receiptId;
	const skipPermissions =
		useStore.getState().skipPermissions[plan.kindId as Provider];
	const created = await spawnJournal.createSaga(
		{
			project: plan.projectId,
			provider: plan.kindId,
			runtime: "hmux",
			useWorktree: plan.useWorktree,
			spaceId: plan.spaceId,
			permissionMode: skipPermissions ? "skip-permissions" : "default",
			...(await worktreePlanFor(plan)),
		},
		key,
	);
	return created.receiptId;
}

async function runStartSaga(
	plan: StartAgentPlan,
): Promise<{ agentId: string }> {
	await ensureProviderLaunchDefaultsProjection();
	const receiptId = await sagaOfPress(plan);
	let running = true;
	const run = runSpawnSagaFromCli({ receiptId }).finally(() => {
		running = false;
	});
	// The first run must share the retry's watch deadline. Wait for its return
	// before accepting a terminal receipt: a retry may still be resuming the
	// previous failure. The race observes runner rejections even after timeout.
	const watch = settledReceipt(receiptId, () => running, plan.answerBy);
	const receipt = await Promise.race([run.then(() => watch), watch]);
	if (receipt.state !== "succeeded")
		throw new Error(spawnFailureMessage(receipt));
	const agentId = artifactIdFromReceipt(receipt, "pane", "agent_registration");
	if (!agentId) throw new Error(receipt.state);
	return { agentId };
}

export function useHubStartAgent(): void {
	const desktops = useStore((state) => state.desktops);
	const projects = useStore((state) => state.projects);
	const installedAgents = useStore((state) => state.installedAgents);
	const sshHosts = useStore((state) => state.sshHosts);

	const seats = useMemo(() => {
		const spaces = new Set(desktops.map((space) => space.id));
		const folders = new Map(projects.map((project) => [project.id, project]));
		return (targetId: string): StartAgentSeat | undefined => {
			const seat = seatOfLaunchTarget(targetId);
			if (!seat || !spaces.has(seat.spaceId)) return undefined;
			const project = folders.get(seat.projectId);
			if (!project) return undefined;
			const capabilities = projectLaunchCapabilities(project, sshHosts);
			return {
				...seat,
				startable: capabilities.startable,
				worktreeSupported: capabilities.worktree_supported,
			};
		};
	}, [desktops, projects, sshHosts]);
	const spaces = useMemo(
		() => new Set(desktops.map((space) => space.id)),
		[desktops],
	);

	const current = useRef({ seats, spaces, installedAgents });
	current.current = { seats, spaces, installedAgents };

	useEffect(() => {
		if (!isMainWindow()) return;
		let disposed = false;
		const pending = listen<HubStartAgentDispatch>(
			"hub://start-agent",
			(event) => {
				void answerHubStartAgent(event.payload, {
					seat: (targetId) => current.current.seats(targetId),
					space: (spaceId) => current.current.spaces.has(spaceId),
					folder: async (path) => {
						const project = await useStore
							.getState()
							.ensureProjectForPath(path);
						return {
							projectId: project.id,
							startable: project.kind === "local",
						};
					},
					kindAllowed: (kindId, projectId) => {
						if (!isActiveProvider(kindId)) return false;
						const project = useStore
							.getState()
							.projects.find((one) => one.id === projectId);
						return (
							project?.kind === "ssh" ||
							(canLaunchProvider(kindId, launchPlatform(false)) &&
								current.current.installedAgents.includes(kindId))
						);
					},
					reveal: revealSpace,
					start: runStartSaga,
					session: (agentId) => {
						const agent = useStore
							.getState()
							.agents.find((one) => one.id === agentId);
						return agent
							? paneHmuxSessionId({ kind: "agent" }, agent)
							: undefined;
					},
					report: hubStartAgentResult,
				});
			},
		);
		void pending.then((unlisten) => {
			if (disposed) unlisten();
		});
		return () => {
			disposed = true;
			void pending.then((unlisten) => unlisten());
		};
	}, []);
}
