import { normalizeSpacesViewOptions, type SpacesViewOptions } from "@/lib/spaces/spacesViewOptions";
import type { UnifiedRow } from "./allSessions";
import { element, fadeWhileScrollable, groupHeading } from "./dom";
import { type HomeGroup, silentComputers } from "./homeProjection";
import { renderHomeSessionRow, renderSilentComputerNotice } from "./homeSessionRow";
import { t } from "./i18n";

/** A group of sessions the switcher can open; Home's Ended fold is not drawn here. */
export type SessionSibling = Pick<HomeGroup, "key" | "label" | "rows">;

/** How the switcher groups and shows its rows: by Space, with the default
 * fields. Home's View options are gone with its Spaces (#3089), so nothing
 * saved can hide a session here. */
export const SWITCHER_VIEW_OPTIONS: SpacesViewOptions = normalizeSpacesViewOptions(undefined, "space");

/** The switcher uses Home's row projection. */
export function renderSessionSwitcher(
	groups: readonly SessionSibling[],
	options: SpacesViewOptions,
	currentId: string,
	opening: string | undefined,
	now: number,
	openSession: (row: UnifiedRow) => void,
): HTMLElement {
	const panel = element("div", "tray__panel tray__panel--sessions");
	if (!groups.length) {
		panel.append(
			element("p", "empty__hint", t("열 수 있는 다른 세션이 없습니다")),
		);
		return panel;
	}
	let selected =
		groups.find((group) =>
			group.rows.some((view) => view.row.sessionId === currentId),
		) ?? groups[0];
	const tabs = element("div", "tabs session-switcher__tabs");
	tabs.setAttribute("role", "tablist");
	const list = element("ul", "list session-switcher__list tray__panel-scroll");
	const draw = () => {
		for (const tab of tabs.querySelectorAll<HTMLButtonElement>("button")) {
			const active = tab.dataset.group === selected?.key;
			tab.classList.toggle("tab--on", active);
			tab.setAttribute("aria-selected", String(active));
		}
		list.replaceChildren(
			...silentComputers(selected.rows).map((computer) => renderSilentComputerNotice(computer, "li")),
		);
		const pins = selected.rows.filter(view => view.pinned === true);
		const rows = selected.rows.filter(view => view.pinned !== true);
		if (pins.length) {
			const heading = element("li", "list__heading");
			heading.append(groupHeading(t("spaces.pane.pinned"), pins.length));
			list.append(heading);
		}
		const drawRows = (rows: SessionSibling["rows"]) => list.append(
			...rows.map((view) => renderHomeSessionRow(
					view,
					options,
					view.row.sessionId === opening,
					now,
					{ open: () => openSession(view.row) },
					view.row.sessionId === currentId,
				),
			),
		);
		drawRows(pins);
		if (pins.length && rows.length) {
			const heading = element("li", "list__heading");
			heading.append(groupHeading(selected.label, rows.length));
			list.append(heading);
		}
		drawRows(rows);
		list.scrollTop = 0;
	};
	for (const group of groups) {
		const tab = element("button", "tab", group.label);
		tab.type = "button";
		tab.dataset.group = group.key;
		tab.setAttribute("role", "tab");
		tab.addEventListener("click", () => {
			selected = group;
			draw();
		});
		tabs.append(tab);
	}
	panel.append(tabs, list);
	fadeWhileScrollable(list, { start: "scroll-fade--start", end: "scroll-fade--end" }, "y");
	draw();
	return panel;
}
