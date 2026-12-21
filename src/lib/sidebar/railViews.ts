/**
 * The rail's views and the one rule that places each (#2847): on the rail,
 * in "More", or nowhere. The rail, "More" and which view a window may show
 * read this list, with each view's rule and where it can open; nothing else
 * keeps a second one.
 *
 * A rail nobody arranged starts with Work, Spaces, Files and Source Control.
 * A view with a `content` rule joins them with its first item (a server, a
 * team, a schedule, a plugin with a view, a task) and then stays: the rail
 * marks it shown the first time it is seen with something in it. Choosing a
 * view in "More" marks it shown too; "Hide" marks it hidden. A view that
 * holds something waiting for the person (a count) is on the rail whatever
 * its mark says. The order is this list's and never follows use.
 */

import { t } from "@/lib/i18n";
import type { SidebarTab } from "@/lib/sidebar/sidebarTabs";
import type { InterfaceMode } from "@/lib/workspace/pane/interfaceMode";

/** How a view earns its icon on a rail the person has not changed. */
type RailViewRule = "start" | "content" | "more";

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
		rule: "start",
		label: () => t("common.space"),
		keywords: ["spaces"],
	},
	// With the first team, which is when the team space shows.
	{
		id: "channels",
		rule: "content",
		label: () => t("team.title"),
		keywords: ["channels", "team"],
		needsTeamSpace: true,
	},
	// With the first task a Slack mention brought in.
	{
		id: "tag",
		rule: "content",
		label: () => t("tag.title"),
		keywords: ["tag", "slack", "mentions"],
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
		rule: "start",
		label: () => t("common.file"),
		keywords: ["files", "folders"],
	},
	// With the first server.
	{
		id: "ssh",
		rule: "content",
		label: () => "SSH",
		keywords: ["ssh", "servers", "hosts"],
	},
	// The id is the persisted key of Source Control.
	{
		id: "github",
		rule: "start",
		label: () => t("common.sourceControl"),
		keywords: ["source control", "git", "changes"],
	},
	// With the first schedule. Dure Tag stays in Basic; Automations needs Pro.
	{
		id: "automations",
		rule: "content",
		label: () => t("automations.title"),
		keywords: ["automations", "schedules"],
		tier: "pro",
	},
	// Plugins, with the first plugin the person added that has a view.
	{
		id: "extension",
		rule: "content",
		label: () => t("common.plugin"),
		keywords: ["plugins", "extensions"],
	},
] as const satisfies readonly RailViewDescriptor[];

export type RailViewId = (typeof RAIL_VIEWS)[number]["id"];

/** The view a tab names, if it is one of the list's. */
export function railView(tab: string): RailViewDescriptor | undefined {
	return RAIL_VIEWS.find((view) => view.id === tab);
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

/** What the person, or the rail on their behalf, said about one view. Keys
 * are view ids, or a plugin container's key for a plugin's own view. */
type RailViewMark = "shown" | "hidden";
export type RailViewMarks = Readonly<Record<string, RailViewMark>>;

export type RailViewPlace = "rail" | "more" | "none";

interface RailViewSignals {
	/** railViewAvailable, or true for a plugin's own view. */
	readonly available: boolean;
	/** The view has something in it now. */
	readonly content?: boolean;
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
	if (rule === "start") return "rail";
	return rule === "content" && signals.content ? "rail" : "more";
}

/** Marks a `content` view shown the first time it is seen with something in
 * it, so it stays once that goes. Undefined when nothing changes. */
export function railViewMarksKeptForContent(
	marks: RailViewMarks,
	contentIds: Iterable<string>,
): RailViewMarks | undefined {
	const kept = [...contentIds].filter((id) => !marks[id]);
	if (kept.length === 0) return undefined;
	return { ...marks, ...Object.fromEntries(kept.map((id) => [id, "shown"])) };
}

export function withRailViewMark(
	marks: RailViewMarks | undefined,
	id: string,
	mark: RailViewMark,
): RailViewMarks {
	return { ...marks, [id]: mark };
}

/** The bundled GitHub plugin. Its view needs no turning on, so a rail that
 * shows every plugin view the person turned on would show it from the start;
 * it starts in "More" instead. */
export const GITHUB_PLUGIN_ID = "dure.github";

/** The key of GitHub's view (pluginSidebarContainerKey), which the rail of an
 * install from before the marks showed. */
const GITHUB_PLUGIN_VIEW_KEY = JSON.stringify([
	GITHUB_PLUGIN_ID,
	"dure.github.views",
	"dure.github.issues",
]);

/**
 * Saved marks, read from durable state. An install that saved state before
 * the rail had marks keeps every icon its rail showed: the app has no record
 * of which views were open lately, and where that is not known, an icon
 * stays. Until 0.4.0, which drops the step for installs that never started
 * a version with marks.
 */
export function normalizeRailViewMarks(
	value: unknown,
	savedBeforeMarks: boolean,
): RailViewMarks {
	if (savedBeforeMarks) {
		return Object.fromEntries(
			[...RAIL_VIEWS.map((view) => view.id), GITHUB_PLUGIN_VIEW_KEY].map(
				(id) => [id, "shown"],
			),
		);
	}
	if (!value || typeof value !== "object" || Array.isArray(value)) return {};
	return Object.fromEntries(
		Object.entries(value).filter(
			(entry): entry is [string, RailViewMark] =>
				entry[1] === "shown" || entry[1] === "hidden",
		),
	);
}
