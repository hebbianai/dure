import { t } from "@/lib/i18n";
import {
	enqueueAgentStart,
	type QueuedStartEnqueueOutcome,
} from "@/lib/ipc/dureAgentStartQueue";
import type { StartNewAgentRequest } from "./newAgentDraft";
import { prepareNewAgentStart } from "./startNewAgent";
import { refreshWorkStartQueue } from "./workStartQueueRuntime";

export interface QueuedNewAgentResult {
	readonly profileId: string;
	readonly outcome: QueuedStartEnqueueOutcome;
}

/** Prepares and enqueues a new-agent start from Work New so it waits in line
 * until this computer and its login have room. Reuses `prepareNewAgentStart`
 * so route resolution, credential preparation, worktree selection, and
 * attachment saving match immediate starts exactly. */
export async function queueNewAgent(
	request: StartNewAgentRequest,
): Promise<QueuedNewAgentResult> {
	if (request.cloud) {
		throw new Error(t("work.queue.cloudUnsupported"));
	}
	const prepared = await prepareNewAgentStart(request);
	const profile = prepared.body.executionProfile;
	// Mirror `QueuedStartCoreV1::validate_for_enqueue`: only forward
	// `accountChoice` when the execution profile is provider-default or carries
	// a concrete `credential_generation`.
	const includeAccountChoice =
		!request.autoProvider && Boolean(request.accountChoice) &&
		(profile?.kind !== "credential_reference" ||
			Boolean(profile.credential_generation));
	const start: Record<string, unknown> = {
		...prepared.body,
		...(includeAccountChoice ? { accountChoice: request.accountChoice } : {}),
	};
	const outcome = await enqueueAgentStart(
		prepared.route.profileId,
		{
			idempotencyKey: request.requestId,
			start,
			source: "desktop_or_cli",
		},
		prepared.route,
	);
	refreshWorkStartQueue(prepared.route.profileId);
	return {
		profileId: prepared.route.profileId,
		outcome,
	};
}
