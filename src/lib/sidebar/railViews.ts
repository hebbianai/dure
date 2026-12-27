/**
 * The rail's views and the one rule that places each (#2847, #4620): on the
 * rail, in "More", or nowhere. The rail, "More" and which view a window may
 * show read this list, with each view's rule and where it can open; nothing
 * else keeps a second one.
 *
 * A rail nobody arranged starts with Work in the main window (and Spaces in a
 * secondary window where Work's icon is omitted). Every other view lives in
 * "More" until the person explicitly pins it ("shown") or something inside it
 * waits for the person (a count). Right-clicking a rail icon offers "Hide"
 * ("hidden"). The order is this list's and never follows use.
 */

import { t } from "@/lib/i18n";
import type { SidebarTab } from "@/lib/sidebar/sidebarTabs";
import type { InterfaceMode } from "@/lib/workspace/pane/interfaceMode";

/** How a view earns its icon on a rail the person has not changed. */
type RailViewRule = "start" | "more";

interface RailViewDescriptor {
	readonly id: Exclude<SidebarTab, "plugin">;
	readonly rule: RailViewRule;
	readonly label: () => string;
	/** English words search finds the view by under any UI language. */
	readonly keywords: readonly string[];
	/** Basic folds a Pro view away: it opens nowhere, its icon included. */
	readonly tier?: InterfaceMode;
	/** Channels opens only while the team space shows (TeamSpaceRoot). */
	readonly needsTeamSpace?: boolean;
	/** Work's icon is the main window's, like Next up: it reveals agents into
	 * that window's Spaces. The view itself opens anywhere something asks. */
	readonly iconInMainWindowOnly?: boolean;
	/** Secondary windows omit Work's icon and lead with Spaces instead. */
	readonly startInSecondaryWindow?: boolean;
}

// Labels are thunks so t() resolves at render time: a module-scope t() call
// would freeze the boot language.
export const RAIL_VIEWS = [
	{
		id: "work",
		rule: "start",
		label: () => t("work.title"),
		keywords: ["work", "agents"],
		iconInMainWindowOnly: true,
	},
	{
		id: "spaces",
		rule: "more",
		label: () => t("common.space"),
		keywords: ["spaces"],
		startInSecondaryWindow: true,
	},
	{
		id: "channels",
		rule: "more",
		label: () => t("team.title"),
		keywords: ["channels", "team"],
		needsTeamSpace: true,
	},
	// The id is the persisted key of the panel that became Sessions.
	{
		id: "recovery",
		rule: "more",
		label: () => t("common.session"),
		keywords: ["sessions", "history", "resume"],
	},
	{
		id: "files",
		rule: "more",
		label: () => t("common.file"),
		keywords: ["files", "folders"],
	},
	{
		id: "ssh",
		rule: "more",
		label: () => "SSH",
		keywords: ["ssh", "servers", "hosts"],
	},
	// The id is the persisted key of Source Control.
	{
		id: "github",
		rule: "more",
		label: () => t("common.sourceControl"),
		keywords: ["source control", "git", "changes"],
	},
	// Automations needs Pro.
	{
		id: "automations",
		rule: "more",
		label: () => t("automations.title"),
		keywords: ["automations", "schedules"],
		tier: "pro",
	},
	{
		id: "extension",
		rule: "more",
		label: () => t("common.plugin"),
		keywords: ["plugins", "extensions"],
	},
] as const satisfies readonly RailViewDescriptor[];

export type RailViewId = (typeof RAIL_VIEWS)[number]["id"];

/** The view a tab names, if it is one of the list's. */
export function railView(tab: string): RailViewDescriptor | undefined {
	return RAIL_VIEWS.find((view) => view.id === tab);
}

/** The default placement rule for a view in the main or a secondary window. */
export function railViewRule(
	view: RailViewDescriptor,
	mainWindow: boolean,
): RailViewRule {
	if (!mainWindow && view.startInSecondaryWindow) return "start";
	return view.rule;
}

/** What a window offers: its interface mode and whether the team space
 * shows. */
export interface RailViewHost {
	readonly mode: InterfaceMode;
	readonly teamSpace: boolean;
}

/** Whether a view can open in this window at all. A window whose saved tab
 * cannot shows Spaces instead, the saved tab untouched. */
export function railViewOpens(view: RailViewDescriptor, host: RailViewHost): boolean {
	return (
		(view.tier !== "pro" || host.mode === "pro") &&
		(!view.needsTeamSpace || host.teamSpace)
	);
}

/** The tab a window shows for its saved tab: Spaces while the saved view
 * cannot open here, the saved tab untouched. */
export function railViewShownTab<Tab extends string>(
	tab: Tab,
	host: RailViewHost,
): Tab | "spaces" {
	const view = railView(tab);
	return view && !railViewOpens(view, host) ? "spaces" : tab;
}

/** Whether a view's entry may be offered, on the rail or in "More". */
export function railViewAvailable(
	view: RailViewDescriptor,
	host: RailViewHost & { readonly mainWindow: boolean },
): boolean {
	return railViewOpens(view, host) && (!view.iconInMainWindowOnly || host.mainWindow);
}

/** What the person said about one view: pinned ("shown") or hidden ("hidden").
 * Keys are view ids, or a plugin container's key for a plugin's own view. */
type RailViewMark = "shown" | "hidden";
export type RailViewMarks = Readonly<Record<string, RailViewMark>>;

export type RailViewPlace = "rail" | "more" | "none";

interface RailViewSignals {
	/** railViewAvailable, or true for a plugin's own view. */
	readonly available: boolean;
	/** Something in the view waits for the person, such as a count. */
	readonly waiting?: boolean;
}

/** The one rule: where a view's entry goes. */
export function railViewPlace(
	rule: RailViewRule,
	mark: RailViewMark | undefined,
	signals: RailViewSignals,
): RailViewPlace {
	if (!signals.available) return "none";
	if (signals.waiting) return "rail";
	if (mark) return mark === "shown" ? "rail" : "more";
	return rule === "start" ? "rail" : "more";
}

export function withRailViewMark(
	marks: RailViewMarks | undefined,
	id: string,
	mark: RailViewMark,
): RailViewMarks {
	return { ...marks, [id]: mark };
}

/** The bundled GitHub plugin, which needs no per-workspace enabling gate. */
export const GITHUB_PLUGIN_ID = "dure.github";

/** Persisted schema version where `"shown"` marks only come from explicit pins.
 * Earlier versions recorded automatic pins from pre-marks installs, content
 * rules, and opening views from More (#4620). */
export const RAIL_VIEWS_EXPLICIT_VERSION = 2;

/**
 * Saved marks, read from durable state. Versions before
 * RAIL_VIEWS_EXPLICIT_VERSION stored automatic `"shown"` marks; drop those
 * once on upgrade while preserving explicit `"hidden"` choices (#4620).
 */
export function normalizeRailViewMarks(
	value: unknown,
	version: unknown,
): RailViewMarks {
	if (!value || typeof value !== "object" || Array.isArray(value)) return {};
	const keepShown = version === RAIL_VIEWS_EXPLICIT_VERSION;
	return Object.fromEntries(
		Object.entries(value).filter(
			(entry): entry is [string, RailViewMark] =>
				entry[1] === "hidden" || (keepShown && entry[1] === "shown"),
		),
	);
}
