/**
 * Whether a provider may trust the folder an agent waits to start in, on home
 * (#3460): the computer's own card, with the same facts and words. Trust
 * always asks for the owner first, whatever the approval setting. The computer
 * alone writes the trust, once it has checked that the start still waits.
 */

import { visiblePath } from "@/lib/ui/visibleText";
import type { HubSessions } from "./allSessions";
import { sendFolderAnswer } from "./approvalAnswers";
import { element } from "./dom";
import type { HubFolderQuestion } from "./folderQuestionWire";
import type { HomeAsk, HomeAskAnswer } from "./homeAsk";
import { showRequest } from "./homeScroll";
import { t } from "./i18n";
import type { createRequestPresses } from "./requestPress";
import "./homeFolderQuestion.css";

/** One question, on the computer that listed it. */
export interface FolderCard {
	readonly hubId: string;
	readonly hubLabel: string;
	readonly question: HubFolderQuestion;
}

/** The questions of the computers that answer now, oldest first on each. */
export function folderCards(hubs: readonly HubSessions[]): FolderCard[] {
	return hubs
		.filter((hub) => hub.reachable)
		.flatMap(({ hubId, hubLabel, folderQuestions = [] }) =>
			folderQuestions.map((question) => ({ hubId, hubLabel, question })),
		);
}

export function folderCardKey({ hubId, question }: FolderCard): string {
	return JSON.stringify([
		"folder",
		hubId,
		question.operation_id,
		question.folder,
		question.provider_id,
		question.account ?? null,
		question.server?.id ?? null,
	]);
}

/** Brings the question of start `operationId` into view in the Work list, after
 * another read of the computers when they haven't told it yet. */
export async function showFolderQuestion(
	hubId: string,
	operationId: string,
	list: {
		root: HTMLElement;
		hubs(): readonly HubSessions[];
		read(): Promise<void>;
		shown(): boolean;
	},
): Promise<void> {
	const show = () =>
		folderCards(list.hubs()).some(
			(card) =>
				card.hubId === hubId &&
				card.question.operation_id === operationId &&
				showRequest(list.root, folderCardKey(card)),
		);
	if (show()) return;
	await list.read();
	if (list.shown()) show();
}

/** `ended` hears of a start the person ended, to say which folder it was. */
export function homeFolderQuestion(ended: (card: FolderCard) => void): HomeAsk<FolderCard> {
	return {
		key: folderCardKey,
		allows: (card) => !card.question.account_gone,
		send: async (gate, card, trust) => {
			const { hubId, question } = card;
			const result = await sendFolderAnswer(gate, folderCardKey(card), hubId, question, trust);
			if (!result) return undefined;
			switch (result.outcome) {
				case "ended":
					ended(card);
					return { after: { state: "sent" }, readAgain: true };
				case "trusted":
					return { after: { state: "sent" }, readAgain: true };
				// The start may still wait, or may have moved on: the computer's
				// next list says which, and the card follows it.
				case "stale":
				case "unknown":
					return { after: undefined, readAgain: true };
				case "phone_not_allowed":
					return {
						after: { state: "failed", problem: "answer.phoneNotAllowed" },
						readAgain: true,
					};
				case "unconfirmed":
					return {
						after: { state: "failed", problem: "home.folderAsk.unconfirmed" },
						readAgain: true,
					};
				case "refused":
					return {
						after: {
							state: "failed",
							problem: trust ? "home.folderAsk.notTrusted" : "home.folderAsk.notEnded",
						},
						readAgain: true,
					};
			}
		},
		failed: "home.keyAsk.failed",
	};
}

/** What each provider's trust covers, as the computer's card says it. */
const EFFECTS: Readonly<Record<string, string>> = {
	antigravity: "home.folderAsk.effectAntigravity",
	claude: "home.folderAsk.effectClaude",
	codex: "home.folderAsk.effectCodex",
};

/** What to add for the person's own login, where accounts take their trust from it. */
const OWN_LOGIN_EFFECTS: Readonly<Record<string, string>> = {
	codex: "home.folderAsk.effectCodexOwnLogin",
};

function trustEffect(
	{ provider_id, account, server }: HubFolderQuestion,
	provider: string,
): string {
	const where = server
		? t("home.folderAsk.onServer", { server: server.name })
		: t("home.folderAsk.onComputer");
	const effect = t(EFFECTS[provider_id] ?? "home.folderAsk.effect", { provider, where });
	const ownLogin = account ? undefined : OWN_LOGIN_EFFECTS[provider_id];
	return ownLogin ? t(ownLogin, { effect, where }) : effect;
}

/** The path whole, on a new line only after a folder, not inside a name. */
function folderPath(folder: string): HTMLElement {
	const path = element("code", "folder-ask__path");
	path.dir = "ltr";
	const names = visiblePath(folder).split("/");
	names.forEach((name, index) => {
		if (index > 1) path.append(document.createElement("wbr"));
		const part = element("span", "folder-ask__name");
		part.append(element("bdi", "", name));
		if (index < names.length - 1) part.append("/");
		path.append(part);
	});
	return path;
}

export function renderFolderCard(
	card: FolderCard,
	answer: HomeAskAnswer | undefined,
	answerFolder: ((card: FolderCard, trust: boolean) => void) | undefined,
	presses: ReturnType<typeof createRequestPresses>,
): HTMLElement {
	const { question } = card;
	const key = folderCardKey(card);
	const gone = question.account_gone === true;
	const agent = question.agent_name;
	const provider = question.provider_name ?? question.provider_id;
	const item = element("li", "needs-you__card work-approval folder-ask");
	item.dataset.request = key;

	const head = element("div", "work-approval__head");
	head.append(
		element("span", "work-approval__agent", question.schedule ?? agent),
		element("span", "work-approval__where", card.hubLabel),
	);
	item.append(
		head,
		element(
			"p",
			"needs-you__ask",
			gone
				? question.server
					? t("home.folderAsk.goneTitleOnServer", { agent, server: question.server.name })
					: t("home.folderAsk.goneTitle", { agent })
				: question.server
					? t("home.folderAsk.titleOnServer", { provider, server: question.server.name })
					: t("home.folderAsk.title", { provider }),
		),
	);
	if (!gone) {
		const account = question.account_name ?? question.account;
		item.append(
			element(
				"p",
				"folder-ask__line",
				account ? t("home.folderAsk.account", { account }) : t("home.folderAsk.ownLogin"),
			),
		);
	}
	item.append(
		folderPath(question.folder),
		element(
			"p",
			"folder-ask__line",
			question.asked_by
				? t("home.folderAsk.askedBy", { asker: question.asked_by, agent })
				: question.schedule
					? t("home.folderAsk.forSchedule", { schedule: question.schedule })
					: t("home.folderAsk.forAgent", { agent }),
		),
		element(
			"p",
			"folder-ask__effect",
			gone
				? t("home.folderAsk.goneEffect")
				: trustEffect(question, provider),
		),
	);
	if (question.schedule && !gone)
		item.append(element("p", "folder-ask__effect", t("home.folderAsk.pausesSchedule")));
	if (answer?.problem) {
		const problem = element("p", "needs-you__problem", t(answer.problem));
		problem.setAttribute("role", "alert");
		item.append(problem);
	}
	if (!answerFolder) return item;

	const buttons = element("div", "needs-you__actions");
	const choice = (trust: boolean, label: string) => {
		const button = element(
			"button",
			trust ? "needs-you__action needs-you__action--primary" : "needs-you__action",
			t(label),
		);
		button.type = "button";
		presses.wire(
			button,
			key,
			() => answer?.state === "sending",
			() => answerFolder(card, trust),
		);
		buttons.append(button);
	};
	choice(false, gone ? "home.folderAsk.endStart" : "home.folderAsk.dontTrust");
	if (!gone) choice(true, "home.folderAsk.trust");
	item.append(buttons);
	return item;
}
