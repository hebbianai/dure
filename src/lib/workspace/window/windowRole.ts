import {
	type AgentSessionSource,
	agentSessionSourceFromSearch,
	agentSessionSourceSearchParams,
} from "@/lib/workspace/window/agentSessionWindowSource";

/** Which window this webview is. Its URL is the only place that says so: the
 *  main window names no role, every other window names exactly one. */
export type WindowRole =
	/** The app's first window; main-only services run here once. */
	| { kind: "main" }
	/** Another full workspace window, opened on one Desktop. */
	| { kind: "desktop"; desktopId: string }
	/** One Desktop's panes without the sidebar or Desktop bar. */
	| { kind: "popout"; desktopId: string }
	/** One agent's diff without workspace chrome. */
	| { kind: "diff"; agentId: string }
	/** A single panel: "source-control", or "presentation" for the large
	 *  window an agent presents one file in. */
	| { kind: "panel"; panel: string }
	/** One agent's Terminal or Chat in a large window; `source` is the
	 *  window and pane it returns to. */
	| { kind: "sessionWindow"; agentId: string; source: AgentSessionSource }
	/** The quick message box (#3098): a small floating window over any app,
	 *  shown by the person's shortcut. It reaches no backend and keeps
	 *  nothing; the window that shows the app's alerts holds its draft. */
	| { kind: "quickMessage" };

type SecondaryWindowRole = Exclude<WindowRole, { kind: "main" }>;
type SecondaryWindowKind = SecondaryWindowRole["kind"];

/** Each secondary kind is named by the URL parameter of the same name. A URL
 *  that names several takes the first kind listed here — the order the entry
 *  point has always rendered them in. */
const DECODE_ROLE: {
	[K in SecondaryWindowKind]: (
		value: string,
		search: string,
	) => Extract<SecondaryWindowRole, { kind: K }>;
} = {
	quickMessage: () => ({ kind: "quickMessage" }),
	panel: (panel) => ({ kind: "panel", panel }),
	popout: (desktopId) => ({ kind: "popout", desktopId }),
	sessionWindow: (agentId, search) => ({
		kind: "sessionWindow",
		agentId,
		source: agentSessionSourceFromSearch(search),
	}),
	diff: (agentId) => ({ kind: "diff", agentId }),
	desktop: (desktopId) => ({ kind: "desktop", desktopId }),
};
const SECONDARY_WINDOW_KINDS = Object.keys(
	DECODE_ROLE,
) as SecondaryWindowKind[];

function roleParams(role: SecondaryWindowRole): Array<[string, string]> {
	switch (role.kind) {
		case "panel":
			return [[role.kind, role.panel]];
		case "popout":
		case "desktop":
			return [[role.kind, role.desktopId]];
		case "diff":
			return [[role.kind, role.agentId]];
		case "sessionWindow":
			return [
				[role.kind, role.agentId],
				...agentSessionSourceSearchParams(role.source),
			];
		case "quickMessage":
			return [[role.kind, "1"]];
	}
}

/** The role this window was opened with. An empty value names no role. */
export function currentWindowRole(
	search: string = typeof location === "undefined" ? "" : location.search,
): WindowRole {
	const params = new URLSearchParams(search);
	for (const kind of SECONDARY_WINDOW_KINDS) {
		const value = params.get(kind);
		if (value) return DECODE_ROLE[kind](value, search);
	}
	return { kind: "main" };
}

/** The app URL that opens a window in `role`; currentWindowRole reads it back. */
export function windowRoleUrl(role: WindowRole): string {
	if (role.kind === "main") return "index.html";
	return `index.html?${new URLSearchParams(roleParams(role))}`;
}
