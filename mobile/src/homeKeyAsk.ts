/**
 * A server key that waits on the person, in home's Needs you section (#1787).
 *
 * An agent added a server whose key nobody has checked, and the computer asks
 * the person on a card. Here the person sees the same facts on their own
 * phone and answers. Accept always asks for the owner first, whatever the
 * approval setting, and only a plain ask can be accepted here: one the
 * computer's card asks twice about is checked on the computer.
 */

import type { HubSessions } from "./allSessions";
import { element } from "./dom";
import { t } from "./i18n";
import type { HubKeyAsk } from "./keyAskWire";
import type { createRequestPresses } from "./requestPress";
import "./homeKeyAsk.css";

/** One waiting key, on the computer that listed it. */
export interface KeyAskCard {
	readonly hubId: string;
	readonly hubLabel: string;
	readonly ask: HubKeyAsk;
}

/** What became of the person's answer, under its card (`keyAskKey`). */
export interface KeyAskAnswer {
	readonly state: "sending" | "sent" | "failed";
	/** Why it did not land, as a locale key. */
	readonly problem?: string;
}

/** The keys that wait, of the computers that answer now and take an answer,
 * newest first. A computer that doesn't answer may have moved on. */
export function keyAskCards(hubs: readonly HubSessions[]): KeyAskCard[] {
	return hubs
		.filter((hub) => hub.reachable)
		.flatMap((hub) =>
			(hub.keyAsks ?? []).map((ask) => ({
				hubId: hub.hubId,
				hubLabel: hub.hubLabel,
				ask,
			})),
		)
		.sort((a, b) =>
			a.ask.since < b.ask.since ? 1 : a.ask.since > b.ask.since ? -1 : 0,
		);
}

/** The ask a card stands for: the computer and the four facts that name it. */
export function keyAskKey({ hubId, ask }: KeyAskCard): string {
	return JSON.stringify([
		"key",
		hubId,
		ask.host_id,
		ask.name,
		ask.fingerprint,
		ask.since,
	]);
}

export type KeyAskPresses = ReturnType<typeof createRequestPresses>;

/** The answers after which the computer is where the key is accepted. */
const REFUSED: ReadonlySet<string> = new Set([
	"home.keyAsk.checkOnComputer",
	"home.keyAsk.notTrusted",
]);

/** A known_hosts name as people read it: `[db.example]:2222` as
 * `db.example:2222`, with brackets kept only around an IPv6 address. The
 * code block keeps the known_hosts form, which is what gets written. */
export function readableName(name: string): string {
	const bracketed = /^\[(.+)\]:(\d+)$/.exec(name);
	if (!bracketed) return name;
	const [, host, port] = bracketed;
	return host.includes(":") ? name : `${host}:${port}`;
}

/** The card: which server, the key, who asked, and the answers this phone
 * may give. */
export function renderKeyAskCard(
	card: KeyAskCard,
	answer: KeyAskAnswer | undefined,
	answerKey: ((card: KeyAskCard, accept: boolean) => void) | undefined,
	presses: KeyAskPresses,
): HTMLElement {
	const { ask } = card;
	const key = keyAskKey(card);
	// A key the computer refused, or wants a closer look at, is accepted
	// there: Accept here would only be refused again.
	const acceptable = ask.plain && !(answer?.problem && REFUSED.has(answer.problem));
	const item = element("li", "needs-you__card key-ask");
	item.dataset.keyAsk = ask.host_id;
	item.dataset.request = key;

	const head = element("div", "home-card__head");
	const who = element("span", "home-card__who");
	const names = element("span", "home-card__names");
	names.append(element("span", "home-card__agent", ask.host_label ?? readableName(ask.name)));
	names.append(element("span", "home-card__project", card.hubLabel));
	who.append(names);
	head.append(who);
	item.append(head);

	item.append(element("p", "needs-you__ask", t("home.keyAsk.ask")));
	const facts = element("div", "key-ask__facts");
	facts.append(element("p", "key-ask__name", ask.name));
	facts.append(
		element("p", "key-ask__type", t("home.keyAsk.keyType", { type: ask.key_type })),
	);
	facts.append(element("p", "key-ask__fingerprint", ask.fingerprint));
	item.append(facts);
	// Context only: who asked never changes what the card offers.
	if (ask.asked_by)
		item.append(
			element("p", "key-ask__asker", t("home.keyAsk.askedBy", { name: ask.asked_by })),
		);
	if (acceptable) item.append(element("p", "key-ask__effect", t("home.keyAsk.effect")));
	else if (!ask.plain)
		item.append(element("p", "needs-you__elsewhere", t("home.keyAsk.checkOnComputer")));
	if (answer?.problem) {
		const problem = element("p", "needs-you__problem", t(answer.problem));
		problem.setAttribute("role", "alert");
		item.append(problem);
	}
	if (!answerKey) return item;

	const buttons = element("div", "needs-you__actions");
	const choice = (accept: boolean) => {
		const button = element(
			"button",
			accept ? "needs-you__action needs-you__action--primary" : "needs-you__action",
			t(accept ? "home.keyAsk.accept" : "home.keyAsk.decline"),
		);
		button.type = "button";
		presses.wire(
			button,
			key,
			() => answer?.state === "sending",
			() => answerKey(card, accept),
		);
		return button;
	};
	buttons.append(choice(false));
	if (acceptable) buttons.append(choice(true));
	item.append(buttons);
	return item;
}
