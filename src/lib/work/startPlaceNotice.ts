import type { ChosenPlace, StartPlaceWhy } from "../../../cli/lib/contracts/start-place.mjs";
import { listOf, sentences, t } from "@/lib/i18n";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { timeUntil } from "@/lib/ui/moment";
import type { AccountProfile, Provider } from "@/types";
import { launchProviderNote, type LaunchProviderNotice } from "./launchProviderNotice";
import { cloudProvider } from "./cloudPlace";
import {
	launchAccountName,
	launchAccountNote,
	launchAccountReset,
	type LaunchAccountNotice,
	type StartNote,
} from "./launchAccountNotice";

export function cloudTaskLimit(alternative: unknown, accounts: readonly AccountProfile[]): string {
	const message = t("work.cloud.taskLimit");
	if (!isDureDomainIdV1(alternative)) return message;
	const account = launchAccountName(alternative, "codex", accounts) ?? alternative;
	return sentences([message, t("work.cloud.loginWithRoom", { account })]);
}

/** Where Dure sent a start that asked for the cloud "if possible", with the
 * names shown at launch. */
export interface StartPlaceNotice {
	place: ChosenPlace;
	provider: Provider;
	/** The account the start took; none for the provider's own login. */
	account?: string;
	/** The name of the account that `why` is about. */
	elsewhere?: string;
}

interface StartNotices {
	providerNotice?: LaunchProviderNotice;
	accountNotice?: LaunchAccountNotice;
	placeNotice?: StartPlaceNotice;
}

/** When a week named in the start's line ends, if it names one. */
export function startNoteReset({ accountNotice, placeNotice, providerNotice }: StartNotices): number | undefined {
	if (providerNotice) return providerNotice.notice.resetsAtMs ?? undefined;
	if (accountNotice) return launchAccountReset(accountNotice);
	return placeNotice?.place.kind === "cloud" ? placeNotice.place.resetsAtMs : undefined;
}

/** Whether the start's question about the cloud still stands: it goes once the
 * person writes to the agent. */
export function offerStands(
	started: { readonly seq: number; readonly cloudOffer?: unknown },
	messages: readonly { readonly seq: number; readonly author: string }[] | undefined,
	viewer: string | undefined,
): boolean {
	return started.cloudOffer !== undefined &&
		!messages?.some(({ seq, author }) => seq > started.seq && author === viewer);
}

/** The one line about everything Dure chose for a start. */
export function startNote(
	{ accountNotice, placeNotice, providerNotice }: StartNotices,
	replied: boolean,
	expired: boolean,
): StartNote | undefined {
	if (providerNotice) return launchProviderNote(providerNotice, expired);
	const account = accountNotice && launchAccountNote(accountNotice, replied, expired);
	if (!placeNotice) return account;
	const { place, provider } = placeNotice;
	const cloud = cloudProvider(provider)?.name ?? provider;
	if (place.kind === "cloud") {
		const note = cloudNote(place, cloud, placeNotice.account, expired);
		const repository = place.setFor;
		return repository === undefined
			? note
			: {
					text: sentences([note.text, t("work.place.setFor", { repository })]),
					whole: [...(note.whole ?? []), repository],
				};
	}
	const why = whyHere(place.why, placeNotice, cloud);
	const text = why ? t("work.place.here", { why }) : t("work.place.hereOnly");
	if (!account) return { text };
	const notice = accountNotice.notice;
	// The account Dure took first joins the sentence as what this computer uses.
	const uses = notice.reason === "first" && !expired
		? usesText(accountNotice.chosen ?? t("work.new.defaultAccount"), notice)
		: account.text;
	return { ...account, text: sentences([text, uses]) };
}

interface Week {
	leftPercent?: number;
	resetsAtMs?: number;
}

function usesText(chosen: string, { leftPercent = 0, resetsAtMs }: Week) {
	const vars = { chosen, left: leftPercent };
	return resetsAtMs === undefined
		? t("work.place.uses", vars)
		: t("work.place.usesWeek", { ...vars, time: timeUntil(resetsAtMs) });
}

function cloudNote(
	place: Extract<ChosenPlace, { kind: "cloud" }>,
	cloud: string,
	account: string | undefined,
	expired: boolean,
): StartNote {
	if (account === undefined) return { text: t("work.place.cloud", { cloud }) };
	const { leftPercent, resetsAtMs } = place;
	const names = { cloud, chosen: account };
	if (leftPercent === undefined || expired)
		return { text: t("work.place.cloudAccount", names), whole: [account] };
	return {
		text: resetsAtMs === undefined
			? t("work.place.cloudLeft", { ...names, left: leftPercent })
			: t("work.place.cloudWeek", { ...names, left: leftPercent, time: timeUntil(resetsAtMs) }),
		whole: [account, ...(resetsAtMs === undefined ? [] : [timeUntil(resetsAtMs)])],
	};
}

const PICKED: Record<string, () => string> = {
	model: () => t("work.place.pick.model"),
	effort: () => t("work.place.pick.effort"),
	permissions: () => t("work.place.pick.permissions"),
	branch: () => t("work.place.pick.branch"),
};

function setupStep({ code = "" }: StartPlaceWhy, provider: Provider, cloud: string): string | undefined {
	const step = cloudProvider(provider)?.failure(code);
	return step && sentences([t("work.place.why.setup", { cloud }), step]);
}

/** Codes of a first message that say nothing about where it is. */
const UNANSWERED: ReadonlySet<string | undefined> = new Set([undefined, "agent_conversation_turn_unconfirmed", "cloud_turn_failed"]);

/** What a start says when Dure can't tell whether the cloud has its task;
 * undefined for a missing step, whose own words say what to do. */
export function unknownPlace(provider: Provider, code: string | undefined): string | undefined {
	const adapter = cloudProvider(provider);
	const cloud = adapter?.name ?? provider;
	if (UNANSWERED.has(code)) return t("work.place.unanswered", { cloud });
	const said = adapter?.failure(code ?? "");
	if (said && code !== "cloud_usage_limit" && code !== "cloud_rate_limit" && code !== "cloud_task_limit") return undefined;
	return sentences([...(said ? [said] : []), t("work.place.unknown", { cloud })]);
}

function whyHere(why: StartPlaceWhy, { provider, elsewhere }: StartPlaceNotice, cloud: string): string | undefined {
	const { files = 0, commits = 0 } = why;
	switch (why.reason) {
		case "files":
			return t("work.place.why.files", { cloud });
		case "picked":
			return t("work.place.why.picked", {
				cloud,
				picks: listOf((why.picked ?? []).flatMap((pick) => PICKED[pick]?.() ?? [])),
			});
		case "repository":
			return t("work.place.why.repository");
		case "unreadable":
			return t("work.place.why.unreadable");
		case "unchecked":
			return t("work.place.why.unchecked");
		case "default_branch":
			return t("work.place.why.defaultBranch");
		case "cloud_task_private":
			if (!why.line || !Number.isSafeInteger(why.line) || why.line < 1) return undefined;
			switch (why.kind) {
				case "home_path":
				case "email":
				case "login":
				case "private_host":
				case "key":
				case "project_rule":
					return t(`work.place.why.${why.kind}`, { line: why.line });
				default:
					return undefined;
			}
		case "unpublished":
			if (files && commits) return t("work.place.why.filesAndCommits");
			if (files) return files === 1 ? t("work.place.why.file") : t("work.place.why.changedFiles", { files });
			return commits === 1 ? t("work.place.why.commit") : t("work.place.why.commits", { commits });
		case "branch":
			return t("work.place.why.branch", { branch: why.name ?? "" });
		case "account":
			return t("work.place.why.account", { account: elsewhere ?? why.id ?? "", cloud });
		case "room":
			return t("work.place.why.room", { cloud });
		case "unmeasured":
			return t("work.place.why.unmeasured");
		case "unused":
			return t("work.place.why.unused", { cloud });
		case "refused":
			if (why.code === "cloud_start_refused") return cloudProvider(provider)?.failure(why.code, why.detail);
			if (why.code === "cloud_task_limit") return t("work.cloud.taskLimit");
			if (why.code === "cloud_usage_limit")
				return elsewhere === undefined
					? t("work.place.why.refusedLimitOwn", { cloud })
					: t("work.place.why.refusedLimit", { cloud, account: elsewhere });
			if (why.code === "cloud_rate_limit")
				return elsewhere === undefined
					? t("work.place.why.refusedRateOwn", { cloud })
					: t("work.place.why.refusedRate", { cloud, account: elsewhere });
			return setupStep(why, provider, cloud) ?? t("work.place.why.refused", { cloud });
		case "setup":
			return setupStep(why, provider, cloud) ?? t("work.place.why.setup", { cloud });
		case "backend":
			return t("work.place.why.backend");
	}
}
