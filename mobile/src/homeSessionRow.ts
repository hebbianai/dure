import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { isMonoRowDetail, isMonoRowField } from "@/lib/spaces/rowInfoLine";
import {
	spacesRowFacets,
	visibleSpacesRowMetadata,
} from "@/lib/spaces/spacesViewProjection";
import type { SpacesViewOptions } from "@/lib/spaces/spacesViewOptions";
import { agentPathText, managedText, recoveryText } from "./agentRowText";
import { opensChatOnly } from "./chat";
import iconBellOff from "./assets/icon-bell-off.svg";
import iconLock from "./assets/icon-lock.svg";
import { agentDot, element, glyph, loader } from "./dom";
import type { CensusActions } from "./censusView";
import { type HomeRow, type HubComputer, homeRowDisplayState } from "./homeProjection";
import { environmentLabel } from "./homeViewLabels";
import { t } from "./i18n";
import { relativeTime } from "./relativeTime";
import { bindPressHold } from "./pressHold";
import { providerGlyph } from "./providerGlyph";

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
 * A computer that sends no agent's state, said once above its rows with the
 * grey mark they wear and what brings their state back (#1750). `tag` fits
 * where it stands: a list item inside a list.
 */
export function renderSilentComputerNotice(computer: HubComputer, tag: "p" | "li"): HTMLElement {
	const notice = element(tag, "silent-computer");
	const mark = element("span", "silent-computer__mark");
	mark.append(agentDot("unknown", { decorative: true }));
	notice.append(
		mark,
		element("span", undefined, t("home.silentComputer", { computer: computer.label })),
	);
	return notice;
}

export function renderHomeSessionRow(
	view: HomeRow,
	options: SpacesViewOptions,
	opening: boolean,
	now: number,
	actions: Pick<CensusActions, "open"> & Partial<Pick<CensusActions, "hold">>,
	current = false,
): HTMLElement {
	const row = view.row;
	const item = element("li", "list__item session-row");
	const open = element("button", "list__open session-row__open");
	open.type = "button";
	open.dataset.sessionId = row.sessionId;
	const state = homeRowDisplayState(view);
	const working = state === "working";
	const lead = element("span", "session-row__lead");
	// While this phone attaches, the loader answers the tap in the mark's
	// place. 12 in the 16px slot: the loader's orbit fills its box where a
	// glyph keeps an inset, so at 16 it read larger than the marks beside it
	// (2026-09-15 승연: "스피너 아이콘이 … 크기감이 커보여").
	lead.append(
		opening
			? loader(12)
			: providerGlyph(view.provider ?? row.source.session.provider_id),
	);
	// A session that cannot be attached yet — starting, restoring, degraded —
	// leads with its lifecycle word, not a sentence (2026-09-15 승연, 안 3):
	// it is why the row does not open, so a long line never cuts it off. An
	// ended one needs no word: its hollow mark and the Ended fold say it.
	const lifecycleWord = !current && isUnattachable(view) && state !== "exited";
	// An agent whose state is not known leads with the words its mark is
	// named by, since a phone shows no mark's name. When its whole computer
	// reports no state, home says that once above the rows and the row keeps
	// only its mark (#1750).
	const stateWords = !lifecycleWord && state === "unknown" && !view.computerSilent;
	// The state rides on the mark's corner, as on the desktop's glyph
	// (AgentActivityGlyph): the same table says which states do. While the
	// loader answers a tap it is the slot's one motion, so no badge. Where
	// the row's words name the state, the mark is not named again.
	if (!opening && AGENT_STATUS_MARK[state].onGlyph) {
		const badge = agentDot(state, { decorative: stateWords });
		badge.classList.add("session-row__badge");
		lead.append(badge);
	}
	open.append(lead);
	const body = element("span", "session-row__body");
	// The shared agent row's lines: the agents above this one over its title,
	// and what it manages under its details. A row with no relation has none.
	const path = view.agent?.path;
	if (path)
		body.append(element("span", "session-row__path", agentPathText(path)));
	body.append(element("span", "session-row__title", row.title));
	const metadata = element("span", "session-row__meta");
	// The mute sign stands before every word, as on the desktop's info line.
	if (view.notificationsMuted) metadata.append(mutedMarker());
	if (lifecycleWord)
		metadata.append(
			infoText(row.source.session.lifecycle, false, "session-row__field"),
		);
	if (stateWords)
		metadata.append(
			infoText(t(AGENT_STATUS_MARK.unknown.labelKey), false, "session-row__field"),
		);
	// What the agent's recovery does on its own leads the words whatever the
	// visible fields, in the same quiet type as they, as on the desktop's row.
	const recovery = view.agent && recoveryText(view.agent, now);
	if (recovery)
		metadata.append(recoveryField(recovery, view.agent?.heldReason === "pinned"));
	// A row on a server says which, whatever the visible fields.
	for (const field of visibleSpacesRowMetadata(
		{ ...view, computer: spacesRowFacets(view).machine.label },
		options.visibleFields,
		{ groupBy: options.groupBy, spaceHeading: options.groupBy === "space", showSpaces: options.showSpaces },
	)) {
		// The desktop's info line (SpacesRows.tsx) is words joined by a middle
		// dot, no glyph before the branch; this row reads the same way
		// (2026-09-15 승연: "웹에서는 이런 구조라 모바일에서도 비슷하게").
		const server = field.field === "machine";
		metadata.append(
			infoText(
				field.field === "environment"
					? environmentLabel(field.value)
					: server
						? t("agents.row.runsOn", { location: field.value })
						: field.value,
				isMonoRowField(field.field),
				server ? "session-row__field session-row__server" : "session-row__field",
			),
		);
	}
	if (options.visibleFields.includes("details") && view.detail)
		metadata.append(
			infoText(view.detail, isMonoRowDetail(view.detailSource), "session-row__field"),
		);
	if (metadata.childElementCount) body.append(metadata);
	const managed = view.agent?.managed;
	if (managed)
		body.append(element("span", "session-row__managed", managedText(managed)));
	if (body.childElementCount === 1) item.classList.add("session-row--single");
	if (current) {
		open.disabled = true;
		open.setAttribute("aria-current", "true");
		// The row itself says it is the one open, the way the selected tab does;
		// a word in the stats column pushed the numbers about (2026-09-15 승연).
		item.classList.add("session-row--current");
	} else if (!row.source.reachable) open.disabled = true;
	else if (!row.source.session.ready) {
		item.classList.add("session-row--unattachable");
		// An ended agent whose computer reads its last conversation opens on
		// it, read only (#844); nothing else that is not ready opens.
		if (opensChatOnly(row.source.session)) open.addEventListener("click", () => actions.open(row.source));
		else open.disabled = true;
	} else open.addEventListener("click", () => actions.open(row.source));
	open.append(body);
	const stats = element("span", "session-row__stats");
	const git = element("span", "session-row__git");
	if (options.visibleFields.includes("gitStatus") && view.git) {
		const dirty = view.git.worktree;
		if (view.git.committed)
			git.append(
				element("span", "session-row__committed", `C${view.git.committed}`),
			);
		if (dirty) git.append(element("span", "session-row__dirty", `W${dirty}`));
		if (view.git.ahead)
			git.append(element("span", undefined, `↑${view.git.ahead}`));
		if (view.git.behind)
			git.append(element("span", undefined, `↓${view.git.behind}`));
	}
	if (git.childElementCount) stats.append(git);
	// The desktop hides the age while the agent is working — the breathing
	// mark in the lead says "now" — and shows it once the session is waiting.
	if (
		options.visibleFields.includes("updated") &&
		view.activityAt !== undefined &&
		!working
	)
		stats.append(
			element(
				"span",
				"session-row__updated",
				relativeTime(view.activityAt, now),
			),
		);
	if (stats.childElementCount) open.append(stats);
	const hold = actions.hold;
	if (row.source.reachable && hold)
		bindPressHold(open, { hold: (rect) => hold(row, rect) });
	item.append(open);
	return item;
}
