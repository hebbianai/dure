/** Follows a start that waits for the person's answer about its folder. They
 * give it in the Work list or on the computer, so New goes on by itself. */
import { askStatus, finished, type NewAttempt, type NewResult, type NewStatus, readNew } from "./newAgent";
import { newAgentTrouble, type NewTrouble, startNotice } from "./newAgentTrouble";

/** As often as the Work list reads its computers. */
const READ_MS = 2_000;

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

const waits = (receipt: NewResult["receipt"] | undefined) =>
	!!receipt && !!newAgentTrouble(receipt, "").folderQuestion;

/** Whether the phone opens on New: a start sent from it isn't settled. One that
 * waited for the person's answer leaves them in the Work list, to give it. */
export function opensOnNew(storage: Pick<Storage, "getItem">): boolean {
	const attempt = readNew(storage)?.attempt;
	return !!attempt && !waits(attempt.result?.receipt);
}

/** Whether a start that waited now runs: the Work list shows its agent, and New
 * is free for the next one. */
export async function startedSince(attempt: NewAttempt, status: NewStatus): Promise<boolean> {
	if (!waits(attempt.result?.receipt)) return false;
	const result = await read(attempt, status);
	return result !== undefined && finished(result);
}

/** The returned function follows on: call it whenever New is drawn. */
export function createStartFollower(ports: {
	status: NewStatus;
	/** The start to follow; none while New isn't shown or does something else. */
	following(): NewAttempt | undefined;
	/** It still waits, or the computer starts it: what New says of that. */
	said(notice: NewTrouble): void;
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
			const notice = receipt && startNotice(receipt, "");
			if (notice && !awaitsStart(notice)) return ports.settled();
			if (notice) ports.said(notice);
			follow();
		}, READ_MS);
	};
}
