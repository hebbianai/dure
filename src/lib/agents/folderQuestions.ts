// The folder questions of this computer's backend and of the servers', as the
// main window's card shows and answers them (#3460).
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { create } from "zustand";
import {
	backendFeedRetryDelayMs,
	installBackendProfileFeedWatch,
} from "@/lib/agents/backendProfileFeedWatch";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { t } from "@/lib/i18n";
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
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useFailedStarts, type WaitingSchedule } from "@/lib/work/failedStartStore";
import type { AccountProfile, Provider } from "@/types";

type Questions = readonly FolderQuestion[];
type Asked = ReadonlyMap<string, Questions>;

const LOCAL = "local";
const NOTHING: Asked = new Map();

/** Reads the questions of a backend in reach again, by its profile. */
const readers = new Map<string, () => void>();

/** The servers this window asks the person for now, by backend profile: each
 * takes their answers, and has said that it hears this app. */
export const useAskingServers = create<{ servers: ReadonlySet<string> }>()(() => ({
	servers: new Set(),
}));

function serverAsks(profileId: string, asks: boolean): void {
	useAskingServers.setState((state) => {
		if (profileId === LOCAL || state.servers.has(profileId) === asks) return state;
		const servers = new Set(state.servers);
		if (asks) servers.add(profileId);
		else servers.delete(profileId);
		return { servers };
	});
}

/** The questions waiting for the person, oldest first, while `asking`: the
 * main window asks, here and on each server with a Dure backend. An app that
 * can't record an answer doesn't, and starts go on as they did. */
export function useFolderQuestions(asking: boolean): Questions {
	const servers = useBackendCompatibilityStore((state) =>
		state.profiles.flatMap(({ id, kind }) => (kind === "ssh" ? [id] : [])).join("\n"),
	);
	const [asked, setAsked] = useState(NOTHING);
	const told = useCallback((profileId: string, questions: Questions) => {
		setAsked((before) => new Map(before).set(profileId, questions));
	}, []);
	const follows = useRef(new Map<string, () => void>());
	useEffect(() => {
		// Each on its own: a server that comes or goes leaves the others followed.
		const wanted = new Set(asking ? [LOCAL, ...servers.split("\n").filter(Boolean)] : []);
		for (const [profileId, stop] of follows.current) {
			if (wanted.has(profileId)) continue;
			follows.current.delete(profileId);
			stop();
		}
		for (const profileId of wanted)
			if (!follows.current.has(profileId)) follows.current.set(profileId, follow(profileId, told));
	}, [asking, servers, told]);
	useEffect(
		() => () => {
			for (const stop of follows.current.values()) stop();
			follows.current.clear();
		},
		[],
	);
	useEffect(() => {
		// A server's schedules aren't among this computer's.
		if (asked !== NOTHING)
			useFailedStarts.getState().questionsChanged(waitingSchedules(asked.get(LOCAL) ?? []));
	}, [asked]);
	return useMemo(
		() => (asking ? [...asked.values()].flat().sort((a, b) => a.askedAtMs - b.askedAtMs) : []),
		[asking, asked],
	);
}

/** Tells the questions of the backend `profileId` reaches whenever they change;
 * returns the stop. */
function follow(
	profileId: string,
	tell: (profileId: string, questions: Questions) => void,
): () => void {
	const here = profileId === LOCAL;
	const profiles: ReadonlySet<string> = new Set([profileId]);
	let latest = 0;
	let told = false;
	let retry: ReturnType<typeof setTimeout> | undefined;
	let stop: (() => void) | undefined;
	let ended = false;
	const read = (failures = 0) => {
		clearTimeout(retry);
		latest += 1;
		const reading = latest;
		readFolderQuestions(here ? undefined : profileId).then(
			(questions) => {
				if (reading !== latest) return;
				told = true;
				tell(profileId, questions);
			},
			(error) => {
				console.error("[folder questions]", profileId, error);
				// The starts there wait all the same.
				if (reading === latest)
					retry = setTimeout(() => read(failures + 1), backendFeedRetryDelayMs(failures));
			},
		);
	};
	const drop = () => {
		clearTimeout(retry);
		latest += 1;
	};
	const answers = here
		? BACKEND_FEATURES.folderTrustAnswers
		: BACKEND_FEATURES.serverFolderTrustAnswers;
	void backendSupports(answers).then(
		(supported) => {
			if (!supported || ended) return;
			stop = installBackendProfileFeedWatch({
				profiles: () => profiles,
				subscribe: subscribeFolderQuestionChanges,
				apply: () => read(),
				opened: () => {
					serverAsks(profileId, true);
					readers.set(profileId, () => read());
					read();
				},
				withdraw: () => {
					serverAsks(profileId, false);
					readers.delete(profileId);
					// No answer reaches a server that is out of reach.
					if (here) return;
					drop();
					if (told) tell(profileId, []);
					told = false;
				},
			});
		},
		(error) => console.error("[folder questions]", error),
	);
	return () => {
		ended = true;
		readers.delete(profileId);
		serverAsks(profileId, false);
		stop?.();
		drop();
	};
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
		waiting.set(agentId, {
			scheduleId: schedule.id,
			name: schedule.name,
			provider,
			sinceMs: askedAtMs,
		});
	}
	return waiting;
}

/** What became of a start once its question was answered. */
export type FolderAnswerOutcome =
	| { readonly kind: "ended" }
	| { readonly kind: "started"; readonly agentIds: readonly string[] }
	/** The provider still doesn't trust the folder. */
	| { readonly kind: "still_untrusted" }
	/** A server refused: the folder isn't as it was when Dure asked. It asks again. */
	| { readonly kind: "folder_changed" }
	/** A server refused: it goes by the Dure app on another computer. */
	| { readonly kind: "other_app" }
	| { readonly kind: "failed" };

/** What Trust came to once it was recorded. */
export type FolderTrustOutcome = Extract<
	FolderAnswerOutcome,
	{ kind: "started" | "still_untrusted" | "failed" }
>;

/** What a server refuses an answer with that the card has more to say about. */
const REFUSED: Readonly<Record<string, "folder_changed" | "other_app">> = {
	folder_trust_folder_changed: "folder_changed",
	folder_trust_other_app: "other_app",
};

/** The person's answer to `question`. Trust also lets the other starts go on
 * that waited in the same place for the same provider and account: the backend
 * reads the provider's record for each. With `replace`, a server that goes by
 * another app goes by this one from then on. */
export async function answerFolderQuestion(
	question: FolderQuestion,
	trust: boolean,
	waiting: readonly FolderQuestion[],
	replace = false,
): Promise<FolderAnswerOutcome> {
	if (!trust) {
		await settleFolderQuestion(question, "end");
		return { kind: "ended" };
	}
	try {
		await giveFolderTrust(question, replace);
	} catch (error) {
		const code = asRecord(error)?.code;
		const refused = typeof code === "string" ? REFUSED[code] : undefined;
		if (!refused) {
			// The question may be another by now, such as for one account instead of
			// all: the card then asks that one.
			readers.get(question.server ?? LOCAL)?.();
			throw error;
		}
		// Going on is what makes the start ask again, about the folder as it is now.
		if (refused === "folder_changed") {
			const receipt = await settleFolderQuestion(question, "go_on");
			// It asks no more: the provider trusts the folder as it is now.
			if (!waitsForFolderTrust(receipt)) return trustedOutcome([receipt]);
		}
		return { kind: refused };
	}
	const own = await settleFolderQuestion(question, "go_on");
	const others = waiting.filter(
		(other) =>
			other.operationId !== question.operationId &&
			other.server === question.server &&
			!other.accountGone &&
			other.provider === question.provider &&
			other.account === question.account,
	);
	const receipts: Receipt[] = [own];
	// One that fails keeps its card, or its start's own report.
	for (const other of others)
		receipts.push(await settleFolderQuestion(other, "go_on").catch(() => undefined));
	return trustedOutcome(receipts);
}

/** Lets the starts go on that wait on `server` by now, once the person trusted
 * projects there: the backend reads the provider's record for each, and one it
 * doesn't trust keeps waiting. */
export async function goOnWhereTrusted(
	server: string,
): Promise<
	readonly { readonly question: FolderQuestion; readonly outcome: FolderTrustOutcome }[]
> {
	const settled = [];
	for (const question of await readFolderQuestions(server)) {
		if (question.accountGone) continue;
		// One that fails keeps its card.
		const receipt = await settleFolderQuestion(question, "go_on").catch(() => undefined);
		if (receipt && !waitsForFolderTrust(receipt))
			settled.push({ question, outcome: trustedOutcome([receipt]) });
	}
	return settled;
}

type Receipt = Record<string, unknown> | undefined;

/** What Trust came to: the receipt of the start asked about, then those of the
 * others it let go on. */
export function trustedOutcome(receipts: readonly Receipt[]): FolderTrustOutcome {
	const own = receipts[0];
	// A delegated worker's: the app lists it once its request is answered.
	const delegated = own?.status === "active" || own?.status === "completed";
	if (!delegated && own?.state !== "succeeded" && own?.state !== "prompt_delivery_uncertain")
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

/** Where the trust holds, in the words of the effects: here, or on the server. */
export function trustPlace(server: string | undefined): string {
	return server ? t("agents.folderTrust.onServer", { server }) : t("agents.folderTrust.here");
}
