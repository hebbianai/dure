// What the menu bar item shows (#3098): Work's list in Work's order, those
// that wait first, a way to the rest and to Channels, then the app's own
// rows, Quick message first; beside the icon, the number the Dock shows. One
// native row takes one picture and one line, so a row is the agent's avatar,
// with the amber dot while it waits (unread words or an open question
// alike), and its name. On Linux, where the tray has no tooltip and a desktop
// may draw no picture in a menu, a line says how many wait, above the rows
// that do.
import { t } from "@/lib/i18n";
import { MENU_BAR_QUIT_ID, type MenuBarNativeModel, type MenuBarRow } from "@/lib/ipc/menuBar";
import {
	CHANNELS_GLYPH,
	type MenuBarPicture,
	menuBarPictureSizes,
	pictureKey,
	providerGlyph,
	trayBadge,
} from "@/lib/menuBar/menuBarPictures";
import { menuBarAccelerator } from "@/lib/quickMessage/systemShortcut";
import { type NamedWorkRow, workRowDetails } from "@/lib/work/conversationList";
import type { WorkConversationPlace } from "@/lib/work/workConversationStore";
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
	quickMessage: string;
	open: string;
	settings: string;
	quit: string;
	waiting(count: number): string;
	/** The same, as a line of the menu itself. */
	waitingLine(count: number): string;
	/** A row's name and what tells it from another of that name. */
	withDetail(name: string, detail: string): string;
}

export function menuBarCopy(): MenuBarCopy {
	return {
		more: (count) => t("app.menuBar.more", { count }),
		channels: t("team.title"),
		empty: t("app.menuBar.empty"),
		quickMessage: t("app.menuBar.quickMessage"),
		open: t("app.menuBar.open"),
		settings: t("app.menuBar.settings"),
		quit: t("app.menuBar.quit"),
		waiting: (count) => t("app.menuBar.waiting", { count }),
		waitingLine: (count) => t("app.menuBar.waitingLine", { count }),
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
	/** The schedules whose run waits for an answer about its folder. */
	schedules?: readonly { readonly scheduleId: string; readonly name: string; readonly provider: string }[];
	/** The saved quick message shortcut while the native side holds it. */
	quickMessageShortcut: string | null;
	look: { platform: DesktopPlatform; dark: boolean; pixelRatio: number };
	copy: MenuBarCopy;
}

/** What a chosen row opens. */
export type MenuBarTarget =
	| { kind: "conversation"; key: string; place?: WorkConversationPlace; agentId?: string }
	| { kind: "work" }
	| { kind: "channels" }
	| { kind: "schedules" }
	| { kind: "quickMessage" }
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

/** A name past the limit, cut to end in "…". Counted in code points, so no
 * character is split. */
function shortName(name: string): string {
	const characters = Array.from(name);
	if (characters.length <= NAME_LIMIT) return name;
	return `${characters.slice(0, NAME_LIMIT - 1).join("").trimEnd()}…`;
}

/** A row's id: its key, which encoded holds no "#". */
function conversationId(key: string): string {
	return `conversation:${encodeURIComponent(key)}`;
}

export function menuBarModel({
	rows,
	waiting,
	count,
	unreadChannels,
	schedules = [],
	quickMessageShortcut,
	look,
	copy,
}: MenuBarFacts): MenuBarModel {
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
	const item = (
		id: string,
		text: string,
		image: string | undefined,
		target?: MenuBarTarget,
		{
			enabled = true,
			accelerator,
			reveal = true,
		}: { enabled?: boolean; accelerator?: string | null; reveal?: boolean } = {},
	) => {
		items.push({
			kind: "item",
			id,
			text,
			...(image === undefined ? {} : { picture: image }),
			...(enabled ? {} : { enabled: false }),
			...(accelerator ? { accelerator } : {}),
			...(reveal ? {} : { reveal: false }),
		});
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
	const named = listed.map((row) => {
		let id = conversationId(row.key);
		for (let more = 2; ids.has(id); more += 1) id = `${conversationId(row.key)}#${more}`;
		ids.add(id);
		return { row, id };
	});
	const conversations = (which: typeof named) => {
		for (const { row, id } of which) {
			const text = (details.get(row.key) ?? []).reduce(copy.withDetail, row.name);
			item(id, text, avatar(providerGlyph(row.provider), row.waits), {
				kind: "conversation",
				key: row.key,
				...(row.place ? { place: row.place } : {}),
				...(row.agentId === undefined ? {} : { agentId: row.agentId }),
			});
		}
	};
	const unlisted = waiting - listed.filter((row) => row.waits).length;
	const moreInWork = () => {
		if (unlisted > 0) item("more", copy.more(unlisted), blank(), { kind: "work" });
	};
	// Windows draws the picture of a row that can't be chosen as a grey
	// square, an empty one too, so that row has none there. Its words keep
	// their place: Windows lines every row's words up past the widest picture.
	const nothingYet = () => {
		if (rows.length > 0 || schedules.length > 0) return;
		const place = look.platform === "windows" ? undefined : blank();
		item("empty", copy.empty, place, undefined, { enabled: false });
	};
	// Work has no row for these, and the number counts them.
	const waitingSchedules = () => {
		for (const { scheduleId, name, provider } of schedules.slice(0, MENU_BAR_ROWS))
			item(`schedule:${encodeURIComponent(scheduleId)}`, shortName(name), avatar(providerGlyph(provider), true), {
				kind: "schedules",
			});
	};
	// The Dock's number counts unread channel messages too, and this row says
	// where they are.
	const channels = () => {
		if (unreadChannels > 0) item("channels", copy.channels, avatar(CHANNELS_GLYPH, true), { kind: "channels" });
	};
	if (look.platform === "linux") {
		// The tray has no tooltip there, and its icon is too small for the
		// number at most scales: the menu says the number in a line of its own.
		// A desktop may draw no picture in a menu, so what waits comes right
		// under that line, and a rule parts it from the rows that rest.
		if (count > 0) item("waiting", copy.waitingLine(count), blank(), undefined, { enabled: false });
		conversations(named.filter(({ row }) => row.waits));
		moreInWork();
		waitingSchedules();
		channels();
		const resting = named.filter(({ row }) => !row.waits);
		if (items.length > 0 && resting.length > 0) items.push({ kind: "separator" });
		conversations(resting);
		nothingYet();
	} else {
		conversations(named);
		moreInWork();
		nothingYet();
		waitingSchedules();
		channels();
	}
	items.push({ kind: "separator" });
	// Always there: the box opens from here also where no key can be held. The
	// system draws the key beside it while the key is held, where it can draw
	// it as that key. The box floats over the app the person is in, so Dure's
	// window stays where it is.
	const accelerator = menuBarAccelerator(quickMessageShortcut, look.platform);
	item("quick-message", copy.quickMessage, blank(), { kind: "quickMessage" }, { accelerator, reveal: false });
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
