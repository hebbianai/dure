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
					if (!ended && reading === latest) setQuestions(read);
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
			other.provider === question.provider &&
			other.account === question.account,
	);
	const receipts = [own];
	for (const other of others) {
		// One that fails keeps its card, or its start's own report.
		const receipt = await settleFolderQuestion(other.operationId, "go_on").catch(() => undefined);
		if (receipt) receipts.push(receipt);
	}
	if (own.state !== "succeeded" && own.state !== "prompt_delivery_uncertain")
		return { kind: waitsForFolderTrust(own) ? "still_untrusted" : "failed" };
	return {
		kind: "started",
		agentIds: receipts.flatMap((receipt) => {
			const agentId = asRecord(receipt.plan)?.agentId;
			return receipt.state === "succeeded" && typeof agentId === "string" ? [agentId] : [];
		}),
	};
}

/** `folder` as it is, with every character that draws nothing or turns the
 * text around spelled out: a name must not read as another folder. */
export function readablePath(folder: string): string {
	return folder.replace(
		/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]|(?! )\p{Zs}/gu,
		(character) => `\\u{${character.codePointAt(0)?.toString(16)}}`,
	);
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
