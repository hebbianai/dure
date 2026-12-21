import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { recoveryText } from "./agentRowText";
import iconBellOff from "./assets/icon-bell-off.svg";
import iconLock from "./assets/icon-lock.svg";
import { agentDot, element, glyph } from "./dom";
import { type HomeRow, type HubComputer, homeRowDisplayState } from "./homeProjection";
import { t } from "./i18n";

/** Reachable computer, session that cannot be attached. */
function isUnattachable(view: HomeRow): boolean {
	const row = view.row;
	return row.source.reachable && !row.source.session.ready;
}

/** A setting's sign on the info line: the glyph its menu item wears, at
 * 12px in the line's muted colour, named for a screen reader. */
function settingSign(icon: string, label: string, className: string): HTMLElement {
	const sign = element("span", `session-row__sign ${className}`);
	sign.setAttribute("role", "img");
	sign.setAttribute("aria-label", label);
	sign.title = label;
	sign.append(glyph(icon, 12));
	return sign;
}

/** The sign that the person muted this agent's notifications, so a quiet
 * agent reads as muted rather than idle: the desktop row's
 * `AgentNotificationsMutedMarker`, at the same size and place. */
function mutedMarker(): HTMLElement {
	return settingSign(iconBellOff, t("agentSetting.notifications.mutedMarker"), "session-row__muted");
}

/** One of the info line's texts: mono for a value a person could paste. */
function infoText(text: string, mono = false, className = ""): HTMLElement {
	return element(
		"span",
		["session-row__text", mono && "session-row__text--mono", className]
			.filter(Boolean)
			.join(" "),
		text,
	);
}

/** What the agent's recovery does on its own, in the same quiet type as the
 * other fields. An agent kept on its account wears the menu's lock before
 * the words: "(kept on this account)" would always be cut on a phone. */
function recoveryField(text: string, pinned: boolean): HTMLElement {
	if (!pinned) return infoText(text, false, "session-row__field");
	const field = element("span", "session-row__field");
	field.append(
		settingSign(iconLock, t("agentSetting.recoveryPin.marker"), "session-row__pinned"),
		infoText(text),
	);
	return field;
}

/**
 * What a row says of its agent's state ahead of its other words, in the
 * quiet type of its info line: the mute sign first, as on the desktop's info
 * line; the lifecycle word of a session that cannot be attached yet; the
 * words an unknown state is named by; and what the agent's recovery does on
 * its own. `namesState` says the words name the state, so its mark is not
 * named again. The open row (`current`) is not called unattachable.
 */
export function rowStateWords(
	view: HomeRow,
	now: number,
	current = false,
): { readonly fields: HTMLElement[]; readonly namesState: boolean } {
	const fields: HTMLElement[] = [];
	const state = homeRowDisplayState(view);
	if (view.notificationsMuted) fields.push(mutedMarker());
	// A session that cannot be attached yet — starting, restoring, degraded —
	// leads with its lifecycle word, not a sentence (2026-09-15 승연, 안 3):
	// it is why the row does not open, so a long line never cuts it off. An
	// ended one needs no word: its hollow mark says it.
	const lifecycleWord = !current && isUnattachable(view) && state !== "exited";
	if (lifecycleWord)
		fields.push(infoText(view.row.source.session.lifecycle, false, "session-row__field"));
	// An agent whose state is not known leads with the words its mark is
	// named by, since a phone shows no mark's name. When its whole computer
	// reports no state, home says that once above the rows and the row keeps
	// only its mark (#1750).
	const namesState = !lifecycleWord && state === "unknown" && !view.computerSilent;
	if (namesState)
		fields.push(infoText(t(AGENT_STATUS_MARK.unknown.labelKey), false, "session-row__field"));
	const recovery = view.agent && recoveryText(view.agent, now);
	if (recovery) fields.push(recoveryField(recovery, view.agent?.heldReason === "pinned"));
	return { fields, namesState };
}

/**
 * A computer that sends no agent's state, said once above its rows with the
 * grey mark they wear and what brings their state back (#1750).
 */
export function renderSilentComputerNotice(computer: HubComputer): HTMLElement {
	const notice = element("p", "silent-computer");
	const mark = element("span", "silent-computer__mark");
	mark.append(agentDot("unknown", { decorative: true }));
	notice.append(
		mark,
		element("span", undefined, t("home.silentComputer", { computer: computer.label })),
	);
	return notice;
}

/**
 * Paired computers that closed cleanly without answering this phone
 * (`HubClientError::Silent`, #3343), said once above the rows in the same
 * quiet style as `renderSilentComputerNotice`.
 */
export function renderNotAnsweringNotice(
	computers: readonly { readonly hubId: string; readonly hubLabel: string }[],
): HTMLElement | undefined {
	const [first, second] = computers;
	if (!first) return undefined;
	const text = !second
		? t("home.notAnswering.one", { computer: first.hubLabel })
		: computers.length === 2
			? t("home.notAnswering.two", { first: first.hubLabel, second: second.hubLabel })
			: t("home.notAnswering.many", { computer: first.hubLabel, others: computers.length - 1 });
	const notice = element("p", "silent-computer not-answering-computer");
	const mark = element("span", "silent-computer__mark");
	mark.append(agentDot("unknown", { decorative: true }));
	notice.append(mark, element("span", undefined, text));
	return notice;
}
