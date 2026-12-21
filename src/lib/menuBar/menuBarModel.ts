// What the menu bar item shows (#3098): Work's list in Work's order, those
// that wait first, a way to the rest and to Channels, then the app's own
// rows; beside the icon, the number the Dock shows. One native row takes one
// picture and one line, so a row is the agent's avatar, with the amber dot
// while it waits (unread words or an open question alike), and its name.
import { t } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { MENU_BAR_QUIT_ID, type MenuBarNativeModel, type MenuBarRow } from "@/lib/ipc/menuBar";
import {
	CHANNELS_GLYPH,
	type MenuBarPicture,
	menuBarPictureSizes,
	pictureKey,
	providerGlyph,
	trayBadge,
} from "@/lib/menuBar/menuBarPictures";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import {
	type NamedWorkRow,
	partyAgentId,
	type WorkConversationRow,
	workRowDetails,
} from "@/lib/work/conversationList";
import type { WorkConversationPlace } from "@/lib/work/workConversationStore";
import {
	organizeWorkRows,
	rowChoices,
	type WorkListChoices,
	type WorkRowProject,
} from "@/lib/work/workSections";
import type { DesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";

/** The most conversations the menu lists. */
export const MENU_BAR_ROWS = 8;

/** The most characters of an agent's name a row shows, its "…" counted. */
const NAME_LIMIT = 48;

/** One of Work's rows, as the menu shows it. */
export interface MenuBarConversation extends NamedWorkRow {
	provider?: string;
	/** Unread words, a question still open, or a question or approval in the
	 * agent's own dialog: one mark for all. */
	waits: boolean;
	/** Where its backend keeps the person's conversation with it, once there
	 * is one. */
	place?: WorkConversationPlace;
	/** The app's agent, when the app runs it. */
	agentId?: string;
}

/** The menu's words, in the app's language. */
export interface MenuBarCopy {
	more(count: number): string;
	channels: string;
	empty: string;
	open: string;
	settings: string;
	quit: string;
	waiting(count: number): string;
	/** A row's name and what tells it from another of that name. */
	withDetail(name: string, detail: string): string;
}

export function menuBarCopy(): MenuBarCopy {
	return {
		more: (count) => t("app.menuBar.more", { count }),
		channels: t("team.title"),
		empty: t("app.menuBar.empty"),
		open: t("app.menuBar.open"),
		settings: t("app.menuBar.settings"),
		quit: t("app.menuBar.quit"),
		waiting: (count) => t("app.menuBar.waiting", { count }),
		withDetail: (name, detail) => t("app.menuBar.rowDetail", { name, detail }),
	};
}

export interface MenuBarFacts {
	/** Work's rows from the top, in Work's order: at least as many as the
	 * menu lists. */
	rows: readonly MenuBarConversation[];
	/** How many of all Work's rows wait. */
	waiting: number;
	/** The number the Dock shows (waitingCount). */
	count: number;
	unreadChannels: number;
	look: { platform: DesktopPlatform; dark: boolean; pixelRatio: number };
	copy: MenuBarCopy;
}

/** What a chosen row opens. */
export type MenuBarTarget =
	| { kind: "conversation"; key: string; place?: WorkConversationPlace; agentId?: string }
	| { kind: "work" }
	| { kind: "channels" }
	| { kind: "open" }
	| { kind: "settings" };

interface MenuBarModel {
	/** What the native side is sent, its pictures by key only. */
	native: Omit<MenuBarNativeModel, "pictures">;
	/** Each picture `native` names, by its key. */
	pictures: Record<string, MenuBarPicture>;
	/** What each row opens, by its id. */
	targets: Record<string, MenuBarTarget>;
}

/** What the tray says while nothing waits. */
const APP_NAME = "Dure";

/** The number beside the icon: none at zero, then up to 99+. */
function menuBarTitle(count: number): string | null {
	if (count <= 0) return null;
	return count > 99 ? "99+" : String(count);
}

/** Work's rows in the order the menu lists them, each with whether it waits:
 * as Work shows them (`organizeWorkRows`), what waits or the person marked
 * unread first, then the groups, without the rows the person hid; and the
 * conversation New has just started (`startedKey`) before all, as Work's
 * list puts it. A row marked unread waits, as its row in Work shows it. */
export function menuBarWorkRows<R extends WorkConversationRow>(
	list: { rows: readonly R[]; every: readonly R[] },
	choices: WorkListChoices,
	projectOf: (row: R) => WorkRowProject | undefined,
	startedKey: string | undefined,
): { row: R; waits: boolean }[] {
	const { rows } = organizeWorkRows(list, choices, projectOf);
	return [...rows.filter((row) => row.key === startedKey), ...rows.filter((row) => row.key !== startedKey)].map(
		(row) => ({ row, waits: row.waits || rowChoices(row, choices).markedUnread }),
	);
}

/** A name past the limit, cut to end in "…". Counted in code points, so no
 * character is split. */
function shortName(name: string): string {
	const characters = Array.from(name);
	if (characters.length <= NAME_LIMIT) return name;
	return `${characters.slice(0, NAME_LIMIT - 1).join("").trimEnd()}…`;
}

/** The person's conversations with the agents on this computer, unread as
 * the always-on count has them (`unreadFrom`, useTeamUnread): the
 * conversations list rests while no window is seen (#2825), and the number
 * beside the icon does not, so the dots follow the number. One with unread
 * words keeps its own count, else counts one; a question still open keeps
 * its mark. A server's stay as the list last read them: the number does not
 * count them either (#2997). */
export function unreadAsCounted(
	directs: readonly DirectConversation[],
	unreadFrom: readonly string[],
): readonly DirectConversation[] {
	const told = new Set(unreadFrom);
	return directs.map((direct) => {
		const agentId = direct.source.profile === LOCAL_BACKEND_PROFILE ? partyAgentId(direct) : undefined;
		if (agentId === undefined) return direct;
		const unread = told.has(agentId) ? Math.max(direct.unread, 1) : 0;
		return unread === direct.unread ? direct : { ...direct, unread };
	});
}

/** A row's id: its key, which encoded holds no "#". */
function conversationId(key: string): string {
	return `conversation:${encodeURIComponent(key)}`;
}

export function menuBarModel({ rows, waiting, count, unreadChannels, look, copy }: MenuBarFacts): MenuBarModel {
	const sizes = menuBarPictureSizes(look.platform, look.pixelRatio);
	const pictures: Record<string, MenuBarPicture> = {};
	const targets: Record<string, MenuBarTarget> = {};
	const items: MenuBarRow[] = [];
	const picture = (each: MenuBarPicture) => {
		const key = pictureKey(each);
		pictures[key] = each;
		return key;
	};
	// Rows without a picture of their own keep the place of one, so their words
	// line up with the names above them.
	const blank = () => picture({ kind: "blank", size: sizes.row });
	const item = (id: string, text: string, image: string, target?: MenuBarTarget, enabled = true) => {
		items.push({ kind: "item", id, text, picture: image, ...(enabled ? {} : { enabled: false }) });
		if (target) targets[id] = target;
	};
	const avatar = (glyph: string, waits: boolean) =>
		picture({ kind: "avatar", glyph, waits, dark: look.dark, size: sizes.row });

	// Names are cut before they are told apart, so two cut alike get what
	// tells them apart; that stays whole.
	const listed = rows.slice(0, MENU_BAR_ROWS).map((row) => ({ ...row, name: shortName(row.name) }));
	// Only the rows in the menu can be mistaken for one another there.
	const details = workRowDetails(listed);
	// Two of Work's rows may share a key, as two conversations with one
	// agent do, and the native side refuses an id named twice.
	const ids = new Set<string>();
	for (const row of listed) {
		const text = (details.get(row.key) ?? []).reduce(copy.withDetail, row.name);
		let id = conversationId(row.key);
		for (let more = 2; ids.has(id); more += 1) id = `${conversationId(row.key)}#${more}`;
		ids.add(id);
		item(id, text, avatar(providerGlyph(row.provider), row.waits), {
			kind: "conversation",
			key: row.key,
			...(row.place ? { place: row.place } : {}),
			...(row.agentId === undefined ? {} : { agentId: row.agentId }),
		});
	}
	const unlisted = waiting - listed.filter((row) => row.waits).length;
	if (unlisted > 0) item("more", copy.more(unlisted), blank(), { kind: "work" });
	if (rows.length === 0) item("empty", copy.empty, blank(), undefined, false);
	// The Dock's number counts unread channel messages too, and this row says
	// where they are.
	if (unreadChannels > 0) item("channels", copy.channels, avatar(CHANNELS_GLYPH, true), { kind: "channels" });
	items.push({ kind: "separator" });
	item("open", copy.open, blank(), { kind: "open" });
	item("settings", copy.settings, blank(), { kind: "settings" });
	items.push({ kind: "separator" });
	// The native side quits through the app's own confirmation.
	item(MENU_BAR_QUIT_ID, copy.quit, blank());

	const mac = look.platform === "macos";
	return {
		native: {
			icon: picture(
				mac ? { kind: "mark", size: sizes.icon } : { kind: "tray", badge: trayBadge(count, sizes.icon), size: sizes.icon },
			),
			iconTemplate: mac,
			// Windows and Linux draw no text beside a tray icon: the number is in
			// the icon there.
			title: mac ? menuBarTitle(count) : null,
			tooltip: count > 0 ? copy.waiting(count) : APP_NAME,
			items,
		},
		pictures,
		targets,
	};
}
