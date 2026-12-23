/** Follows a start that waits for the person's answer about its folder. They
 * give it in the Work list or on the computer, so New goes on by itself. */
import { finished, inProgress, type NewAnswer, type NewAttempt, type NewResult } from "./newAgent";
import { newAgentTrouble, type NewTrouble } from "./newAgentTrouble";

/** As often as the Work list reads its computers. */
const READ_MS = 2_000;

export type NewStatus = (
	hubId: string,
	input: { schemaVersion: 1; idempotencyKey: string; includeStart: true },
) => Promise<NewAnswer<NewResult>>;

export function askStatus(
	{ hubId, input }: NewAttempt,
	status: NewStatus,
): Promise<NewAnswer<NewResult>> {
	return status(hubId, {
		schemaVersion: 1,
		idempotencyKey: input.idempotencyKey,
		includeStart: true,
	});
}

async function read(attempt: NewAttempt, status: NewStatus): Promise<NewResult | undefined> {
	try {
		const answer = await askStatus(attempt, status);
		return "result" in answer ? answer.result : undefined;
	} catch {
		return undefined;
	}
}

/** Whether New has something to follow. */
export function awaitsStart(said: NewTrouble | undefined): boolean {
	return !!said?.folderQuestion || said?.starting === true;
}

/** Whether the start the person left New to answer about now runs: the Work list
 * shows its agent, and New is free for the next one. */
export async function startedSinceLeft(attempt: NewAttempt, status: NewStatus): Promise<boolean> {
	if (!attempt.leftToAnswer) return false;
	const result = await read(attempt, status);
	return result !== undefined && finished(result);
}

/** The returned function follows on: call it whenever New is drawn. */
export function createStartFollower(ports: {
	status: NewStatus;
	/** The start to follow; none while New isn't shown or does something else. */
	following(): NewAttempt | undefined;
	/** The question was answered, and the computer starts the agent. */
	starting(): void;
	/** The start ended, whichever way. */
	settled(): void;
}): () => void {
	let next: ReturnType<typeof setTimeout> | undefined;
	return function follow(): void {
		if (next !== undefined) return;
		next = setTimeout(async () => {
			const attempt = ports.following();
			const receipt = attempt && (await read(attempt, ports.status))?.receipt;
			next = undefined;
			if (!attempt || ports.following() !== attempt) return;
			if (receipt && inProgress(receipt)) ports.starting();
			else if (receipt && !newAgentTrouble(receipt, "").folderQuestion) {
				ports.settled();
				return;
			}
			follow();
		}, READ_MS);
	};
}
