import {
	parseAgentExecutionProfileV1,
	parseAgentInteractionBindingV1,
} from "@/lib/agents/chat/agentConversationContract";
import { asRecord } from "@/lib/payloadGuards";
import { validWorktree } from "../../../cli/lib/contracts/agent-spawn-worktree.mjs";
import {
	createRunRequester,
	invalidRunReceipt,
	nativeRunEvidence,
	runWorktreeEvidence,
} from "./dureAgentRun";
import type { ParsedWorktree } from "./dureAgentRunWorktree";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";
import { isReviewHead } from "./dureProjects";
import { isDureDomainIdV1 } from "./dureProtocolIdentity";

export interface PullRequestReview {
	readonly state: "waiting" | "yes" | "not-yet";
	readonly reader: string;
	readonly answeredBy?: "person";
	readonly head: string;
	readonly reason: string;
}

const FULL_COMMIT = /^[a-f0-9]{40}(?:[a-f0-9]{24})?$/i;

function parseReview(value: unknown): PullRequestReview | undefined {
	const review = asRecord(value);
	if (!review) return;
	const { state, reader, head, reason, answeredBy } = review;
	if (
		(state !== "waiting" && state !== "yes" && state !== "not-yet") ||
		typeof reader !== "string" || !reader.trim() ||
		!isReviewHead(head) ||
		(answeredBy !== undefined && (answeredBy !== "person" || state === "waiting")) ||
		typeof reason !== "string" || (state === "not-yet" && !reason.trim())
	) return;
	return { state, reader, head, reason, answeredBy };
}

/** A URL identifies a PR across repositories and successive PRs on the same branch. */
function teamPullRequests(pullRequests: unknown) {
	const failedChecks: string[] = [];
	const reviews = new Map<string, PullRequestReview>();
	for (const value of Array.isArray(pullRequests) ? pullRequests : []) {
		const pr = asRecord(value);
		if (
			!pr || (pr.state !== "opened" && pr.state !== "reopened") ||
			typeof pr.number !== "number" || !Number.isSafeInteger(pr.number) || pr.number < 1 ||
			typeof pr.url !== "string" || !pr.url.endsWith(`/pull/${pr.number}`)
		) continue;
		const checks = asRecord(pr.checks);
		if (
			checks?.state === "failed" &&
			typeof checks.headCommit === "string" && FULL_COMMIT.test(checks.headCommit) &&
			Number.isSafeInteger(checks.atMs)
		) failedChecks.push(pr.url);
		const review = parseReview(pr.review);
		if (review) reviews.set(pr.url, review);
	}
	return {
		...(failedChecks.length ? { failedChecks } : {}),
		...(reviews.size ? { reviews } : {}),
	};
}

/** Only the generation that reported the agent can supply its launch. */
export function readAgentRun(agentId: string, authority: DureBackendRouteAuthorityV1) {
	return listedRun(agentId, { authority });
}

export function readTeamAgentRun(agentId: string, profileId: string, repository: string) {
	return listedRun(agentId, { profileId, repository });
}

async function listedRun(
	agentId: string,
	target: { authority: DureBackendRouteAuthorityV1 } | { profileId: string; repository: string },
): Promise<({ operationId: string } & ReturnType<typeof teamPullRequests>) | undefined> {
	const profile = "profileId" in target ? target.profileId : undefined;
	const { result } = await createRunRequester(undefined, profile)(
		"agent_spawn.list",
		{ schemaVersion: 1, selector: agentId },
		"authority" in target ? { kind: "exact", authority: target.authority } : { kind: "complete_selected_snapshot" },
	);
	const runs = asRecord(result)?.runs;
	if (!Array.isArray(runs)) throw invalidRunReceipt();
	const run = runs.map(asRecord).find((entry) => entry?.agentId === agentId);
	if (!run) return undefined;
	const { operationId } = run;
	if (!isDureDomainIdV1(operationId)) throw invalidRunReceipt();
	if ("authority" in target) return { operationId };
	const notices = result.pullRequestObservation;
	if (Array.isArray(notices) && notices.some((notice) => asRecord(notice)?.repository === target.repository)) {
		return { operationId };
	}
	return { operationId, ...teamPullRequests(run.pullRequests) };
}

function structuredLaunchSessionId(
	completed: unknown[],
	agentId: string,
	providerId: string,
): string | undefined {
	const stage = asRecord(completed[1]);
	const evidence = asRecord(stage?.evidence);
	if (
		stage?.stage !== "structured_launch" ||
		evidence?.stage !== "structured_launch" ||
		evidence.binding === undefined
	) {
		return undefined;
	}
	const binding = parseAgentInteractionBindingV1(evidence.binding);
	if (!binding || binding.agentId !== agentId || binding.providerId !== providerId) {
		throw invalidRunReceipt();
	}
	return binding.interactionSessionId;
}

/** Read only the launch facts the current runtime cannot supply, on the
 * same backend generation that reported the Agent: what `dure run` presents
 * a Run with (its name, project, workspace, parent and start), and for a
 * terminal Run the Session and generation it launched. */
export async function readRunLaunch(
	authority: DureBackendRouteAuthorityV1,
	agentId: string,
	operationId: string,
) {
	const { result } = await createRunRequester()(
		"agent_spawn.status",
		{ schemaVersion: 1, operationId },
		{ kind: "exact", authority },
	);
	const receipt = asRecord(result.receipt);
	const plan = asRecord(receipt?.plan);
	const request = asRecord(plan?.request);
	const launch = asRecord(plan?.launch);
	const completed = receipt?.completed;
	const target = asRecord(plan?.authority);
	const executionProfile =
		request?.executionProfile === undefined
			? undefined
			: parseAgentExecutionProfileV1(request.executionProfile);
	if (
		result.schemaVersion !== 1 ||
		receipt?.schemaVersion !== 1 ||
		receipt.operationId !== operationId ||
		plan?.operationId !== operationId ||
		plan.agentId !== agentId ||
		!isDureDomainIdV1(plan.workspaceId) ||
		target?.backendId !== authority.backend.id ||
		!launch ||
		(launch.interactionProfile === "native_cli"
			? !isDureDomainIdV1(launch.sessionId)
			: launch.interactionProfile !== "structured_protocol") ||
		!Array.isArray(completed) ||
		!request ||
		typeof request.agentName !== "string" ||
		!isDureDomainIdV1(request.providerId) ||
		(request.executionProfile !== undefined && !executionProfile) ||
		!validWorktree(request.worktree)
	)
		throw invalidRunReceipt();
	const planned = request.worktree as ParsedWorktree;
	const identity = {
		operationId,
		workspaceId: plan.workspaceId,
		providerId: request.providerId,
	};
	const facts = {
		...identity,
		agentId,
		agentName: request.agentName as string,
		projectId: target.projectId,
		...(executionProfile ? { executionProfile } : {}),
		parent: request.parentAgent ?? request.parent ?? undefined,
		// Only the starting computer can resolve this link to a local lead.
		...(asRecord(request.parentClient) ? { hasClientParent: true } : {}),
		startedAtMs: receipt.createdAtMs,
		...(planned.kind === "cloud" && planned.environmentId !== undefined
			? { cloudEnvironmentId: planned.environmentId }
			: {}),
		worktree: runWorktreeEvidence(
			completed,
			{
				workspaceId: plan.workspaceId,
				worktree: planned,
			},
			receipt.checkoutRegistration,
		),
	};
	if (launch.interactionProfile === "native_cli") {
		return {
			interactionProfile: "native_cli" as const,
			...facts,
			...nativeRunEvidence(completed, identity, launch.sessionId as string),
		};
	}
	const interactionSessionId = structuredLaunchSessionId(
		completed,
		agentId,
		request.providerId,
	);
	return {
		interactionProfile: "structured_protocol" as const,
		...facts,
		...(interactionSessionId ? { interactionSessionId } : {}),
	};
}
