// The menu bar item on macOS, the tray icon on Windows and Linux (#3098). It
// belongs to the whole app rather than to a window, so the window that shows
// the app's alerts keeps it, as it keeps the app icon's badge
// (alertingWindowServices.ts). This keeps the native item on the menu's model
// (menuBarModel.ts) and opens what the person chooses in it.
import { followWaitingCount, waitingCount } from "@/lib/agents/waitingCount";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { readNeedsPerson } from "@/lib/agents/needsPersonFacts";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { runAppCommand } from "@/lib/commands/appCommandRunner";
import { currentLang, ensureLangLoaded, t } from "@/lib/i18n";
import { isTauri } from "@/lib/ipc/core";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	type MenuBarNativeModel,
	type MenuBarPixels,
	menuBarShow,
	onMenuBarChosen,
} from "@/lib/ipc/menuBar";
import {
	MENU_BAR_ROWS,
	type MenuBarConversation,
	type MenuBarCopy,
	type MenuBarFacts,
	type MenuBarTarget,
	menuBarCopy,
	menuBarModel,
	menuBarWorkRows,
	unreadAsCounted,
} from "@/lib/menuBar/menuBarModel";
import { drawMenuBarPicture, type MenuBarPicture } from "@/lib/menuBar/menuBarPictures";
import { disposableListener } from "@/lib/platform/disposableListener";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { directConversations, watchDirectConversations } from "@/lib/team/direct/appDirectConversations";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { openWorkConversation } from "@/lib/work/openWorkConversation";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { startedRowKey, useWorkNewStore } from "@/lib/work/workNewStore";
import { workPreviewOn } from "@/lib/work/workPreview";
import { readWorkConversationList, readWorkRowName } from "@/lib/work/workRows";
import { repositoryProject } from "@/lib/work/workSections";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { type DesktopPlatform, detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";
import { useStore } from "@/store";

/** What the menu lists, beside how it looks and its words. */
type MenuBarList = Omit<MenuBarFacts, "look" | "copy">;

/** What decides how the pictures look. */
interface MenuBarLook {
	read(): { dark: boolean; pixelRatio: number };
	/** Calls `changed` when that may have changed, until the returned function
	 * is called. */
	follow(changed: () => void): () => void;
}

interface MenuBarItemDeps {
	platform?: DesktopPlatform;
	/** Whether a native side is there to show it. */
	available?: () => boolean;
	show?: (model: MenuBarNativeModel) => Promise<"shown" | "unavailable">;
	onChosen?: (chosen: (id: string) => void) => Promise<() => void>;
	draw?: (picture: MenuBarPicture) => Promise<MenuBarPixels>;
	/** What the menu lists, as the app holds it now. */
	read?: () => MenuBarList;
	/** Calls `changed` whenever what `read` reads may have changed, and keeps
	 * it current, until the returned function is called. */
	follow?: (changed: () => void) => () => void;
	look?: MenuBarLook;
	/** Calls `changed` when the app's language changes, once its words are
	 * there, until the returned function is called. */
	followLanguage?: (changed: () => void) => () => void;
	copy?: () => MenuBarCopy;
	/** Opens what a chosen row names. */
	open?: (target: MenuBarTarget) => Promise<void>;
	/** Runs a sync later, so a burst of changes builds the model once. */
	defer?: (run: () => void) => void;
}

/** Keeps the native item on the menu's model until the returned function is
 * called. A model is sent only when it changed, with every picture it names;
 * once the native side answers that it has no place for the item, nothing is
 * sent again. */
export function installMenuBarItem({
	platform = detectDesktopPlatform(),
	available = isTauri,
	show = menuBarShow,
	onChosen = onMenuBarChosen,
	draw = drawMenuBarPicture,
	read = readMenuBarList,
	follow = followMenuBarList,
	look = windowLook,
	followLanguage = followAppLanguage,
	copy = menuBarCopy,
	open = openMenuBarTarget,
	defer = (run) => setTimeout(run, 0),
}: MenuBarItemDeps = {}): () => void {
	if (!available()) return () => undefined;
	let over = false;
	let sent: string | undefined;
	let turn = 0;
	let pending = false;
	/** What the rows of the model last sent open. */
	let targets: Record<string, MenuBarTarget> = {};
	const pictures = new Map<string, Promise<MenuBarPixels>>();
	const picture = (key: string, each: MenuBarPicture) => {
		let drawn = pictures.get(key);
		if (!drawn) {
			drawn = draw(each).then((pixels) => {
				// The native side refuses a picture without pixels.
				if (!(pixels.width >= 1 && pixels.height >= 1 && pixels.rgba.length > 0)) {
					throw new Error(`the picture ${key} has no pixels`);
				}
				return pixels;
			});
			// One that failed is drawn again the next time.
			drawn.catch(() => pictures.delete(key));
			pictures.set(key, drawn);
		}
		return drawn;
	};

	const send = async () => {
		if (over) return;
		const model = menuBarModel({ ...read(), look: { platform, ...look.read() }, copy: copy() });
		const signature = JSON.stringify(model.native);
		if (signature === sent) return;
		sent = signature;
		const mine = ++turn;
		let pixels: Record<string, MenuBarPixels>;
		try {
			pixels = Object.fromEntries(
				await Promise.all(
					Object.entries(model.pictures).map(async ([key, each]) => [key, await picture(key, each)] as const),
				),
			);
		} catch (error) {
			sent = undefined;
			console.warn("[menu-bar] could not draw the menu bar item's pictures", error);
			return;
		}
		// A later model went out while these were drawn.
		if (over || mine !== turn) return;
		targets = model.targets;
		try {
			if ((await show({ ...model.native, pictures: pixels })) === "unavailable") stop();
		} catch (error) {
			console.warn("[menu-bar] the menu bar item refused its menu", error);
		}
	};
	const sync = () => {
		if (over || pending) return;
		pending = true;
		defer(() => {
			pending = false;
			void send();
		});
	};

	const stops = [
		follow(sync),
		look.follow(sync),
		followLanguage(sync),
		disposableListener(
			onChosen((id) => {
				const target = targets[id];
				if (!target) return;
				open(target).catch((error) => {
					console.warn("[menu-bar] could not open what was chosen in the menu bar", error);
				});
			}),
		),
	];
	function stop() {
		if (over) return;
		over = true;
		for (const each of stops) each();
	}
	sync();
	return stop;
}

/** The row the person chose, in this window. */
async function openMenuBarTarget(target: MenuBarTarget): Promise<void> {
	const sidebar = useWindowSidebarStore.getState();
	switch (target.kind) {
		case "conversation":
			// It brings the window forward and opens the conversation in Work,
			// or in Channels while Work shows the old screen.
			if (target.place) return openWorkConversation(target.place);
			await bringWindowForward();
			if (workPreviewOn()) useWorkConversationStore.getState().select(target.key);
			else if (target.agentId !== undefined) useWorkViewStore.getState().select(target.agentId);
			// As a conversation opens: a folded sidebar stays folded.
			sidebar.setTab("work");
			return;
		case "work":
			await bringWindowForward();
			sidebar.setTab("work");
			return;
		case "channels":
			await bringWindowForward();
			sidebar.setTab("channels");
			return;
		case "settings":
			await bringWindowForward();
			runAppCommand({ command: "open-settings" });
			return;
		case "open":
			// The native side brought the window forward already.
			return;
	}
}

let listed: { inputs: readonly unknown[]; rows: MenuBarConversation[]; waiting: number } | undefined;

/** Work's rows as the menu shows them, and the counts beside them. The rows
 * are read again only when something they are made of changed: the count's
 * facts change with every terminal output. */
function readMenuBarList(): MenuBarList {
	const state = useStore.getState();
	const direct = directConversations();
	// The conversations list rests while no window is seen, when the menu is
	// looked at, and the number does not: the dots read the number's unread.
	const { unreadFrom } = useTeamUnread.getState();
	const choices = useWorkListChoices.getState();
	const inputs = [
		state.agents,
		state.pinnedPanes,
		state.projects,
		choices,
		agentRelationsOfState(state),
		readNeedsPerson(),
		useAgentAttention.getState().displayStates,
		state.sessionActivity,
		state.sessionTitle,
		state.sessionCwd,
		conversationPresentationRevision(),
		direct.getState(),
		unreadFrom,
		// The agent New just started, which Work lists first.
		useWorkNewStore.getState().started,
		currentLang(),
	];
	if (!listed || inputs.some((input, index) => input !== listed?.inputs[index])) {
		const rows = menuBarWorkRows(
			readWorkConversationList(unreadAsCounted(direct.getState().rows, unreadFrom)),
			choices,
			(row) => repositoryProject(state.projects, row.agent?.app.projectId),
			startedRowKey(useWorkNewStore.getState()),
		);
		const { sources } = direct.getState();
		const computerOf = (profile: string) =>
			profile === LOCAL_BACKEND_PROFILE
				? t("common.backend.thisComputer")
				: (sources.find((source) => source.profile === profile)?.server ?? t("common.remote"));
		listed = {
			inputs,
			// Only those the menu lists are named.
			rows: rows.slice(0, MENU_BAR_ROWS).map(({ row, waits }): MenuBarConversation => {
				const profile = row.agent?.profile ?? row.direct?.source.profile ?? LOCAL_BACKEND_PROFILE;
				const organization = row.direct && direct.workspaceOf(row.direct.source.profile)?.organization;
				const app = row.agent?.app;
				return {
					key: row.key,
					name: readWorkRowName(row),
					computer: row.direct?.source.server ?? computerOf(profile),
					...(app
						? {
								provider: app.provider,
								agentId: app.id,
								agent: { name: app.name, branch: app.branch, worktreePath: app.worktreePath },
							}
						: {}),
					waits,
					...(row.direct && organization ? { place: { organization, conversation: row.direct.conversation } } : {}),
				};
			}),
			waiting: rows.filter(({ waits }) => waits).length,
		};
	}
	return {
		rows: listed.rows,
		waiting: listed.waiting,
		// The badge's number, whatever its own switch says.
		count: waitingCount(),
		unreadChannels: useTeamUnread.getState().channels,
	};
}

/** The facts the badge's number reads and Work's rows are made of. Holds the
 * conversations list's watch, which keeps the person's conversations on
 * every backend current while a window is seen. */
function followMenuBarList(changed: () => void): () => void {
	const stops = [
		followWaitingCount(changed),
		useStore.subscribe((state, previous) => {
			if (
				state.agents !== previous.agents ||
				state.pinnedPanes !== previous.pinnedPanes ||
				state.projects !== previous.projects ||
				state.layouts !== previous.layouts ||
				state.spaces !== previous.spaces ||
				state.sessionActivity !== previous.sessionActivity ||
				state.sessionTitle !== previous.sessionTitle ||
				state.sessionCwd !== previous.sessionCwd
			) {
				changed();
			}
		}),
		useAgentAttention.subscribe((state, previous) => {
			if (state.displayStates !== previous.displayStates || state.recoveryWaits !== previous.recoveryWaits) {
				changed();
			}
		}),
		useWorkNewStore.subscribe((state, previous) => {
			if (state.started !== previous.started) changed();
		}),
		// The rows the person hid, marked unread or put in a section.
		useWorkListChoices.subscribe(changed),
		subscribeConversationPresentation(changed),
		directConversations().subscribe(changed),
		watchDirectConversations(),
	];
	return () => {
		for (const stop of stops) stop();
	};
}

const DARK = "(prefers-color-scheme: dark)";

/** The menus' look as this window reads it, and the screen's scale. */
const windowLook: MenuBarLook = {
	read: () => ({
		dark: globalThis.matchMedia?.(DARK).matches ?? false,
		pixelRatio: globalThis.devicePixelRatio || 1,
	}),
	follow(changed) {
		const scheme = globalThis.matchMedia?.(DARK);
		scheme?.addEventListener("change", changed);
		// A query for the scale now, asked again once it no longer holds.
		let scale: MediaQueryList | undefined;
		const rescaled = () => {
			watchScale();
			changed();
		};
		const watchScale = () => {
			scale?.removeEventListener("change", rescaled);
			scale = globalThis.matchMedia?.(`(resolution: ${globalThis.devicePixelRatio || 1}dppx)`);
			scale?.addEventListener("change", rescaled);
		};
		watchScale();
		return () => {
			scheme?.removeEventListener("change", changed);
			scale?.removeEventListener("change", rescaled);
		};
	},
};

/** The window's document carries the language its words are drawn in
 * (useAppLanguage): the menu follows it once that catalog is loaded. */
function followAppLanguage(changed: () => void): () => void {
	const told = () => {
		void ensureLangLoaded(currentLang()).then(changed, changed);
	};
	const observer = new MutationObserver(told);
	observer.observe(document.documentElement, { attributes: true, attributeFilter: ["lang"] });
	// The first model may be read before its language's catalog.
	told();
	return () => observer.disconnect();
}
