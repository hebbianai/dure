// The folder questions of this computer's backend, as the main window's card
// shows and answers them (#3460).
import { useEffect, useState } from "react";
import { installBackendProfileFeedWatch } from "@/lib/agents/backendProfileFeedWatch";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { BACKEND_FEATURES, backendSupports } from "@/lib/ipc";
import {
	type FolderQuestion,
	type FolderTrustScope,
	giveFolderTrust,
	readFolderQuestions,
	settleFolderQuestion,
	subscribeFolderQuestionChanges,
	waitsForFolderTrust,
} from "@/lib/ipc/dureFolderQuestions";
import { asRecord } from "@/lib/payloadGuards";
import { useFailedStarts, type WaitingSchedule } from "@/lib/work/failedStartStore";
import type { AccountProfile, Provider } from "@/types";

const NONE: readonly FolderQuestion[] = [];
const LOCAL: ReadonlySet<string> = new Set(["local"]);

/** The questions waiting for the person, oldest first, while `asking`: the
 * main window asks. An app that can't record an answer doesn't, and starts go
 * on as they did. */
export function useFolderQuestions(asking: boolean): readonly FolderQuestion[] {
	const [questions, setQuestions] = useState(NONE);
	useEffect(() => {
		if (!asking) return;
		let stop: (() => void) | undefined;
		let ended = false;
		let latest = 0;
		const read = () => {
			const reading = ++latest;
			readFolderQuestions().then(
				(read) => {
					if (ended || reading !== latest) return;
					setQuestions(read);
					useFailedStarts.getState().questionsChanged(waitingSchedules(read));
				},
				(error) => console.error("[folder questions]", error),
			);
		};
		void backendSupports(BACKEND_FEATURES.folderTrustAnswers).then(
			(supported) => {
				if (!supported || ended) return;
				stop = installBackendProfileFeedWatch({
					profiles: () => LOCAL,
					subscribe: subscribeFolderQuestionChanges,
					apply: read,
					opened: read,
					withdraw: () => undefined,
				});
			},
			(error) => console.error("[folder questions]", error),
		);
		return () => {
			ended = true;
			stop?.();
		};
	}, [asking]);
	return asking ? questions : NONE;
}

/** The schedules that wait, each once, by the agent the run would start. */
export function waitingSchedules(
	questions: readonly FolderQuestion[],
): ReadonlyMap<string, WaitingSchedule> {
	const waiting = new Map<string, WaitingSchedule>();
	const counted = new Set<string>();
	for (const { agentId, schedule, provider, askedAtMs } of questions) {
		if (!agentId || !schedule || counted.has(schedule.id)) continue;
		counted.add(schedule.id);
		waiting.set(agentId, { scheduleId: schedule.id, name: schedule.name, provider, sinceMs: askedAtMs });
	}
	return waiting;
}

/** What became of a start once its question was answered. */
export type FolderAnswerOutcome =
	| { readonly kind: "ended" }
	| { readonly kind: "started"; readonly agentIds: readonly string[] }
	/** The provider still doesn't trust the folder. */
	| { readonly kind: "still_untrusted" }
	| { readonly kind: "failed" };

/** The person's answer to `question`. Trust also lets the other starts go on
 * that waited for the same provider and account: the backend reads the
 * provider's record for each. */
export async function answerFolderQuestion(
	question: FolderQuestion,
	trust: boolean,
	waiting: readonly FolderQuestion[],
): Promise<FolderAnswerOutcome> {
	if (!trust) {
		await settleFolderQuestion(question.operationId, "end");
		return { kind: "ended" };
	}
	await giveFolderTrust(question);
	const own = await settleFolderQuestion(question.operationId, "go_on");
	const others = waiting.filter(
		(other) =>
			other.operationId !== question.operationId &&
			!other.accountGone &&
			other.provider === question.provider &&
			other.account === question.account,
	);
	const receipts: Receipt[] = [own];
	// One that fails keeps its card, or its start's own report.
	for (const other of others)
		receipts.push(await settleFolderQuestion(other.operationId, "go_on").catch(() => undefined));
	return trustedOutcome(receipts);
}

type Receipt = Record<string, unknown> | undefined;

/** What Trust came to: the receipt of the start asked about, then those of the
 * others it let go on. */
export function trustedOutcome(
	receipts: readonly Receipt[],
): Exclude<FolderAnswerOutcome, { kind: "ended" }> {
	const own = receipts[0];
	if (own?.state !== "succeeded" && own?.state !== "prompt_delivery_uncertain")
		return { kind: waitsForFolderTrust(own) ? "still_untrusted" : "failed" };
	return {
		kind: "started",
		agentIds: receipts.flatMap((receipt) => {
			const agentId = asRecord(receipt?.plan)?.agentId;
			return receipt?.state === "succeeded" && typeof agentId === "string" ? [agentId] : [];
		}),
	};
}

/** The provider and account a folder is trusted for, by the names the person
 * knows. No account name: the person's own login. */
export function folderTrustNames(
	{ provider, account }: Pick<FolderTrustScope, "provider" | "account">,
	accounts: readonly AccountProfile[],
): { provider: string; account?: string } {
	const label = PROVIDERS[provider as Provider]?.label ?? provider;
	if (account === null) return { provider: label };
	const listed = accounts.find((it) => it.dir.split(/[\\/]/).pop() === account);
	return { provider: label, account: listed?.name ?? account };
}
