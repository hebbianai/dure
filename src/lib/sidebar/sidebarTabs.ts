const SIDEBAR_TABS = [
  "work",
  "spaces",
  "channels",
  "tag",
  "recovery",
  "files",
  "extension",
  "plugin",
  "ssh",
  "github",
  "automations",
] as const;

export type PersistedSidebarTab = (typeof SIDEBAR_TABS)[number];
export type SidebarTab = PersistedSidebarTab;

const SIDEBAR_TAB_SET = new Set<string>(SIDEBAR_TABS);

export function normalizeSidebarTab(value: unknown): PersistedSidebarTab {
  return typeof value === "string" && SIDEBAR_TAB_SET.has(value)
    ? (value as PersistedSidebarTab)
    : "spaces";
}

/** What a workspace window's main area shows: the Work view of every agent,
 * or the Spaces deck people arrange and type into. */
export type MainView = "work" | "spaces" | "channels";

/** The ONE rule for the main view: it follows the window's sidebar tab. The
 * Work tab shows Work and the Channels tab Channels; every other tab works
 * on Spaces and shows the deck. */
export function mainViewOf(tab: SidebarTab): MainView {
  return tab === "work" || tab === "channels" ? tab : "spaces";
}

/** The main view on screen. Channels is the main view only while the team
 * space shows; a window still on the Channels tab without it shows the deck. */
export function shownMainView(view: MainView, channelsShown: boolean): MainView {
  return view === "channels" && !channelsShown ? "spaces" : view;
}

/** The title bar shows the Space tabs only while a Space is on screen: in
 * Work and Channels they say nothing about what the window shows (#3103). */
export function showsSpaceTabs(view: MainView): boolean {
  return view === "spaces";
}
