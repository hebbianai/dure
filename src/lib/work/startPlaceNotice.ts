import type { ChosenPlace, StartPlaceWhy } from "../../../cli/lib/contracts/start-place.mjs";
import { listOf, sentences, t } from "@/lib/i18n";
import { timeUntil } from "@/lib/ui/moment";
import type { Provider } from "@/types";
import { cloudProvider } from "./cloudPlace";
import {
	launchAccountNote,
	launchAccountReset,
	type LaunchAccountNotice,
	type StartNote,
} from "./launchAccountNotice";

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
	accountNotice?: LaunchAccountNotice;
	placeNotice?: StartPlaceNotice;
}

/** When a week named in the start's line ends, if it names one. */
export function startNoteReset({ accountNotice, placeNotice }: StartNotices): number | undefined {
	if (accountNotice) return launchAccountReset(accountNotice);
	return placeNotice?.place.kind === "cloud" ? placeNotice.place.resetsAtMs : undefined;
}

/** The one line about everything Dure chose for a start. */
export function startNote(
	{ accountNotice, placeNotice }: StartNotices,
	replied: boolean,
	expired: boolean,
): StartNote | undefined {
	const account = accountNotice && launchAccountNote(accountNotice, replied, expired);
	if (!placeNotice) return account;
	const { place, provider } = placeNotice;
	const cloud = cloudProvider(provider)?.name ?? provider;
	if (place.kind === "cloud") return cloudNote(place, cloud, placeNotice.account, expired);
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
		case "unused":
			return t("work.place.why.unused", { cloud });
		case "setup": {
			const step = cloudProvider(provider)?.failure(why.code ?? "");
			return sentences([t("work.place.why.setup", { cloud }), ...(step ? [step] : [])]);
		}
		case "backend":
			return t("work.place.why.backend");
	}
}
