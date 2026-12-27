import { useSurfaceCommit } from "@/components/common/usePageWork";
import {
	Bot,
	Download,
	Ellipsis,
	Folder,
	GitBranch,
	LayoutGrid,
	MessagesSquare,
	Pin,
	Plug,
	Settings,
	Workflow,
} from "lucide-react";
import {
	type ComponentProps,
	type ComponentType,
	type ReactElement,
	type ReactNode,
	useState,
	useSyncExternalStore,
} from "react";
import { PluginMark } from "@/components/plugins/PluginMark";
import { useRailViews } from "@/components/sidebar/useRailViews";
import { followLocalUnread, followWaitingCount, readLocalUnread, readWorkUnread } from "@/lib/agents/waitingCount";
import { needYouOnly } from "@/lib/team/teamUnread";
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuItem,
	ContextMenuTrigger,
} from "@/components/ui/context-menu";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Titled, Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { resolveLang, t } from "@/lib/i18n";
import { useEffectiveSidebarTab } from "@/components/workspace/useInterfaceMode";
import { useNeedsPerson, useWorkNeedsPerson } from "@/components/agents/useNeedsPerson";
import {
	pluginLocalizedText,
	type DurePluginViewContainer,
} from "@/lib/plugins/durePlugins";
import { pluginSidebarContainerKey } from "@/lib/plugins/pluginSidebarSelection";
import {
	RAIL_ICON_SIZE,
	RAIL_ITEM_BASE,
	railItemSurface,
} from "@/lib/sidebar/railTone";
import { RAIL_VIEWS, type RailViewId } from "@/lib/sidebar/railViews";
import { useShortcutKeys } from "@/lib/settings/catalogShortcuts";
import { formatShortcutLabels } from "@/lib/settings/shortcutBindings";
import { lastInputWasKeyboard } from "@/lib/ui/inputModality";
import { cn } from "@/lib/utils";
import {
	appReleaseMessageKey,
	closeUpdateCard,
	openUpdateCard,
} from "@/lib/updates/updateNotice";
import { useUpdateNoticeSnapshot } from "@/lib/updates/useUpdateNoticeSnapshot";
import { SIDEBAR_RAIL_WIDTH } from "@/lib/sidebar/windowSidebarState";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useStore } from "@/store";

/** The icon rail on the far left. A click on an icon switches the panel
 *  beside it; a click on the icon already selected folds or unfolds it.
 *
 *  Which views it shows, and in what order, is lib/sidebar/railViews's one
 *  list and rule (#2847); useRailViews feeds it. This file only draws. */
//
// Glyphs follow design 2386:41102. Spaces is LayoutGrid, not the design's Bot
// (owner decision 2026-09-04): the panel holds the places where work happens.
// Bot is Work's, the overview of every agent (#732). Source Control is the
// branch, not the octocat: the GitHub mark means the GitHub service and stays
// with GitHub-specific surfaces (owner decision 2026-09-03). Puzzle stays
// unused: a plugin view may pick it, and two equal glyphs on a rail without
// labels cannot be told apart.
const RAIL_ICONS: Record<RailViewId, ComponentType<{ className?: string }>> = {
	work: Bot,
	spaces: LayoutGrid,
	channels: MessagesSquare,
	files: Folder,
	github: GitBranch,
	automations: Workflow,
	extension: Plug,
};

/** Plugins sits below the divider, after the plugins' own views. */
const BELOW_DIVIDER: ReadonlySet<RailViewId> = new Set(["extension"]);

/** What a click on the item you are already on will do. */
function railToggleHint(sidebarOpen: boolean): string {
	return sidebarOpen
		? t("sidebar.rail.hideSidebar")
		: t("sidebar.rail.showSidebar");
}

/** One rail item: its chip, its tooltip and its count. Radix triggers wrap
 * it with `asChild`; their handlers and state reach the button through
 * `...rest`. */
function RailButton({
	label,
	hint,
	selected,
	count = 0,
	className,
	children,
	...rest
}: {
	/** The accessible name. */
	label: string;
	/** The tooltip: what a click does, which can differ from the name. */
	hint: string;
	/** The chip stays while the sidebar is folded (2104:15771). */
	selected: boolean;
	count?: number;
} & Omit<ComponentProps<"button">, "aria-label">) {
	return (
		// The app's own tooltip, not the `title` attribute's (owner report
		// 2026-09-08); `aria-label` carries the name, the tooltip the hint.
		<Tooltip>
			<TooltipTrigger asChild>
				<button
					type="button"
					className={cn(RAIL_ITEM_BASE, "relative", railItemSurface(selected), className)}
					aria-label={label}
					{...rest}
				>
					{children}
					{count > 0 ? (
						<span
							className="absolute -top-0.5 -right-0.5 min-w-3.5 rounded-full bg-status-blocked px-1 text-center text-[9px] leading-3.5 font-semibold text-status-blocked-foreground"
							aria-hidden="true"
						>
							{Math.min(count, 99)}
						</span>
					) : null}
				</button>
			</TooltipTrigger>
			<TooltipContent side="right">{hint}</TooltipContent>
		</Tooltip>
	);
}

/** The right-click menu every view's icon offers. The hide is deferred one
 * task so the menu finishes closing before its trigger unmounts. */
function RailHideMenu({
	label,
	onHide,
	children,
}: {
	label: string;
	onHide: () => void;
	children: ReactElement;
}) {
	return (
		<ContextMenu>
			<ContextMenuTrigger asChild>{children}</ContextMenuTrigger>
			<ContextMenuContent>
				<ContextMenuItem onSelect={() => setTimeout(onHide, 0)}>
					{label}
				</ContextMenuItem>
			</ContextMenuContent>
		</ContextMenu>
	);
}

export function ActivityRail({
	onOpenSettings,
	pluginContainers = [],
}: {
	onOpenSettings: () => void;
	pluginContainers?: DurePluginViewContainer[];
}) {
	useSurfaceCommit("commit.rail");
	const sidebarOpen = useWindowSidebarStore((state) => state.open);
	const sidebarTab = useEffectiveSidebarTab();
	const showTab = useWindowSidebarStore((state) => state.showTab);
	const openPluginSelection = useWindowSidebarStore((state) => state.openPluginView);
	// The selected plugin view, as search reads it; a key no plugin offers
	// matches no icon.
	const activePluginContainerKey = useWindowSidebarStore(
		(state) => state.pluginSelection?.containerKey ?? null,
	);
	const toggleSidebar = useWindowSidebarStore((state) => state.toggle);
	// The count never disagrees with the list it leads to: Work's rows wait on
	// the map Next up and the Dock badge count (an exit only while the
	// person's message waits for its agent), Spaces' rollups on the whole map.
	// Without Work (another window) it stays on Spaces.
	const needsPerson = useNeedsPerson();
	const workNeeds = useWorkNeedsPerson();
	// Work belongs to the main window, like Next up: it reveals agents into
	// that window's Spaces, and only it observes attention for notifications.
	const attentionTab: RailViewId = isMainWindow() ? "work" : "spaces";
	// Unread direct messages and mentions: what alerts the person in
	// Channels, counted where they are elsewhere. What their agents told them
	// counts on Work, where the new screen reads it (#2970); without it, on
	// Channels. On Work an agent counts once: as unread when its words wait
	// unread, else as needing the person.
	const agentsOnWork = attentionTab === "work";
	const teamUnread = useSyncExternalStore(
		agentsOnWork ? followWaitingCount : followLocalUnread,
		agentsOnWork ? readWorkUnread : readLocalUnread,
	);
	const attentionCount = agentsOnWork
		? needYouOnly(workNeeds.keys(), teamUnread)
		: needsPerson.size;
	const workUnread = agentsOnWork ? teamUnread.agents : 0;
	const channelsUnread = teamUnread.channels + (agentsOnWork ? 0 : teamUnread.agents);
	const schedulesWaiting = useFailedStarts((state) => state.schedules.size);
	// What each tab counts for the person, in its badge and its name.
	const railCounts: Partial<Record<RailViewId, { count: number; label: string }>> = {
		[attentionTab]: {
			count: attentionCount + workUnread,
			label: [
				attentionCount > 0 && t("spaces.rail.needsAttention", { n: attentionCount }),
				workUnread > 0 && t("team.rail.unread", { count: workUnread }),
			]
				.filter(Boolean)
				.join(", "),
		},
		channels: {
			count: channelsUnread,
			label: t("team.rail.unread", { count: channelsUnread }),
		},
		// Their runs wait for an answer about a folder, and Work lists none.
		automations: {
			count: schedulesWaiting,
			label: t("spaces.rail.needsAttention", { n: schedulesWaiting }),
		},
	};
	// A view that counts something for the person keeps its icon on the rail.
	const waiting = new Set(
		RAIL_VIEWS.filter((view) => (railCounts[view.id]?.count ?? 0) > 0).map(
			(view) => view.id,
		),
	);
	const views = useRailViews({ pluginContainers, waiting });
	const [moreOpen, setMoreOpen] = useState(false);
	const language = useStore((state) => state.language);
	const lang = resolveLang(language);
	const updateNotices = useUpdateNoticeSnapshot();
	const updateCount = updateNotices.unresolvedCount;
	// Closing the card leaves the mark and its count in place.
	const toggleUpdateCard = updateNotices.open ? closeUpdateCard : openUpdateCard;
	const release = updateNotices.notices[0]?.appRelease;
	const updateLabel = updateCount !== 1
		? t("sidebar.rail.updatesNeedAction", { count: updateCount })
		: release
			? t(appReleaseMessageKey(release), { version: release.version })
			: t("sidebar.rail.updatesNeedAction.one");

	/** Opens a view; on the one already open, folds or unfolds the sidebar. */
	const openView = (id: RailViewId) => {
		if (sidebarTab === id) toggleSidebar();
		else showTab(id);
	};
	const showPluginView = (containerKey: string) =>
		openPluginSelection({ containerKey, viewId: null });
	const openPluginView = (containerKey: string) => {
		if (sidebarTab === "plugin" && activePluginContainerKey === containerKey) {
			toggleSidebar();
		} else {
			showPluginView(containerKey);
		}
	};

	const viewItem = (view: (typeof RAIL_VIEWS)[number]) => {
		const { id, label } = view;
		const Icon = RAIL_ICONS[id];
		// The chip stays while the sidebar is folded. aria-pressed says what the
		// chip says, "this tab is selected"; aria-expanded, "its panel shows".
		const selected = sidebarTab === id;
		const labelText = label();
		const counted = railCounts[id];
		const badge = counted && counted.count > 0 ? counted : undefined;
		const name = badge ? `${labelText} · ${badge.label}` : labelText;
		return (
			<RailHideMenu
				key={id}
				// An icon that holds a count stays until nothing waits.
				label={t(badge ? "sidebar.rail.hideWhenNothingWaits" : "sidebar.rail.hide")}
				onHide={() => views.hide(id)}
			>
				<RailButton
					label={name}
					// On the item you are already on, a click folds the sidebar,
					// so its tooltip says so (owner report 2026-09-08).
					hint={selected ? railToggleHint(sidebarOpen) : name}
					selected={selected}
					count={badge?.count}
					aria-pressed={selected}
					aria-expanded={selected && sidebarOpen}
					onClick={() => openView(id)}
				>
					<Icon className={RAIL_ICON_SIZE} />
				</RailButton>
			</RailHideMenu>
		);
	};

	const pluginItem = (contribution: DurePluginViewContainer) => {
		const label = pluginLocalizedText(contribution.container.title, lang);
		const containerKey = pluginSidebarContainerKey(contribution);
		const selected =
			sidebarTab === "plugin" && activePluginContainerKey === containerKey;
		return (
			<RailHideMenu
				key={containerKey}
				label={t("sidebar.rail.hide")}
				onHide={() => views.hide(containerKey)}
			>
				<RailButton
					label={label}
					hint={selected ? railToggleHint(sidebarOpen) : label}
					selected={selected}
					aria-pressed={selected}
					aria-expanded={selected && sidebarOpen}
					onClick={() => openPluginView(containerKey)}
				>
					<PluginMark icon={contribution.container.icon} className={RAIL_ICON_SIZE} />
				</RailButton>
			</RailHideMenu>
		);
	};

	const placed = (place: "rail" | "more", below: boolean) =>
		RAIL_VIEWS.filter(
			(view) => views.place(view.id) === place && BELOW_DIVIDER.has(view.id) === below,
		);
	// The open view's icon may be off the rail (hidden while open, or saved
	// before it was): then "More", where it is listed, wears the chip.
	const openInMore =
		sidebarTab === "plugin"
			? views.plugins("more").some(
					(contribution) =>
						pluginSidebarContainerKey(contribution) === activePluginContainerKey,
				)
			: RAIL_VIEWS.some(
					(view) => view.id === sidebarTab && views.place(view.id) === "more",
				);
	const moreItem = (
		key: string,
		icon: ReactNode,
		label: string,
		open: () => void,
	) => (
		<div key={key} className="group/more flex items-center gap-0.5">
			<DropdownMenuItem className="min-w-0 flex-1" onSelect={open}>
				{icon}
				<span className="truncate">{label}</span>
			</DropdownMenuItem>
			<Titled title={t("sidebar.rail.pin")} side="right">
				<button
					type="button"
					className="my-0.5 flex size-6 shrink-0 items-center justify-center rounded-sm text-muted-foreground/70 opacity-0 transition-opacity hover:bg-glass-menu-hover hover:text-popover-foreground focus-visible:bg-glass-menu-hover focus-visible:text-popover-foreground focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring group-hover/more:opacity-100 group-focus-within/more:opacity-100"
					aria-label={t("sidebar.rail.pinItem", { name: label })}
					onClick={(event) => {
						event.stopPropagation();
						views.keep(key);
						setMoreOpen(false);
					}}
				>
					<Pin className="size-3" />
				</button>
			</Titled>
		</div>
	);
	const moreViewItem = (view: (typeof RAIL_VIEWS)[number]) => {
		const Icon = RAIL_ICONS[view.id];
		return moreItem(view.id, <Icon className={RAIL_ICON_SIZE} />, view.label(), () =>
			showTab(view.id),
		);
	};
	const moreLabel = t("sidebar.rail.more");
	const settingsLabel = t("sidebar.rail.settings");
	const settingsShortcut = formatShortcutLabels(useShortcutKeys("open-settings"));
	const settingsTooltip = settingsShortcut
		? `${settingsLabel} (${settingsShortcut})`
		: settingsLabel;
	return (
		// 레일과 패널 사이 경계는 --border가 아니라 glass 헤어라인이다. 사이드바
		// 전체가 하나의 표면이고 레일은 그 안의 구획이라, 창 바깥 테두리와 같은
		// 굵기로 그으면 레일이 별개 패널처럼 떨어져 보인다.
		//
		// 폭은 테두리 포함이다 (2061:13945 — Figma는 선을 안쪽에 긋고,
		// Tailwind preflight의 border-box도 같다). 값은 SIDEBAR_RAIL_WIDTH
		// 한 곳에서만 정한다 — 사이드바 접힘 폭이 같은 값을 써야 한다.
		//
		// 헤어라인은 패널이 열려 있을 때만 긋는다. 접히면 레일 오른쪽에 있는 건
		// 패널이 아니라 워크스페이스 카드이고, 그 경계는 이미 카드의 여백·모서리·
		// 그림자가 맡는다 — 접힌 시안(2104:15791)의 레일 오른쪽 끝에 선이 없는
		// 이유다. 남겨 두면 카드 그림자 바로 옆에 세로줄이 하나 더 생겨 레일이
		// 셸에서 떨어진 별개 패널처럼 보인다.
		//
		// pt-0.5 is room for the count badges, which sit 2px outside their item
		// (-top-0.5). The Sidebar wrapper clips overflow, so with no top padding
		// the first item's badge lost its top edge (owner report 2026-10-10).
		<div
			className={cn(
				"flex shrink-0 flex-col items-center gap-1 pt-0.5 pb-2.5",
				sidebarOpen && "border-r border-glass-hairline",
			)}
			style={{ width: SIDEBAR_RAIL_WIDTH }}
		>
			{placed("rail", false).map(viewItem)}
			{/* The divider parts the views from the plugins' own. It sits right
			    below the views (2061:13945: 8px margin, a 24px line), not at the
			    rail's foot. With no plugin view and no Plugins after it, the
			    divider is alone and hides. */}
			<div className="flex flex-col items-center gap-1">
				<div className="my-2 h-px w-6 bg-glass-hairline only:hidden" />
				{views.plugins("rail").map(pluginItem)}
				{placed("rail", true).map(viewItem)}
			</div>
			<DropdownMenu open={moreOpen} onOpenChange={setMoreOpen}>
				<DropdownMenuTrigger asChild>
					<RailButton label={moreLabel} hint={moreLabel} selected={openInMore}>
						<Ellipsis className={RAIL_ICON_SIZE} />
					</RailButton>
				</DropdownMenuTrigger>
				<DropdownMenuContent
					side="right"
					align="start"
					className="w-auto min-w-44"
					onCloseAutoFocus={(event) => {
						const doc =
							(event.currentTarget as HTMLElement | null)?.ownerDocument ??
							document;
						if (!lastInputWasKeyboard(doc)) event.preventDefault();
					}}
				>
					{/* Alone only when every view the person can see is on the rail. */}
					<DropdownMenuLabel className="hidden max-w-56 font-normal only:block">
						{t("sidebar.rail.moreEmpty")}
					</DropdownMenuLabel>
					{placed("more", false).map(moreViewItem)}
					{views.plugins("more").map((contribution) => {
						const containerKey = pluginSidebarContainerKey(contribution);
						return moreItem(
							containerKey,
							<PluginMark icon={contribution.container.icon} className={RAIL_ICON_SIZE} />,
							pluginLocalizedText(contribution.container.title, lang),
							() => showPluginView(containerKey),
						);
					})}
					{placed("more", true).map(moreViewItem)}
				</DropdownMenuContent>
			</DropdownMenu>
			{updateCount > 0 ? (
				<Titled title={updateLabel} side="right">
					<button
						type="button"
						className={cn(
							RAIL_ITEM_BASE,
							railItemSurface(false),
							"relative mt-auto",
						)}
						aria-label={updateLabel}
						aria-expanded={updateNotices.open}
						onClick={toggleUpdateCard}
					>
						<Download className={RAIL_ICON_SIZE} />
						<span
							// A neutral count, not the attention tone: orange on this rail
							// means an agent is waiting on a decision (the Spaces badge);
							// an available update is optional maintenance and only needs
							// to be seen (owner call 2026-09-15). The selection tint —
							// brightness says "worth a look", the app's rule.
							className="absolute -top-0.5 -right-0.5 min-w-3.5 rounded-full bg-foreground/[0.13] px-1 text-center text-[9px] leading-3.5 font-semibold text-foreground"
							aria-hidden="true"
						>
							{Math.min(updateCount, 99)}
						</span>
					</button>
				</Titled>
			) : null}
			{/* Settings remains the final rail action. The update affordance, when
			    present, owns the bottom spacer immediately above it. */}
			<Titled title={settingsTooltip} side="right">
				<button
					type="button"
					className={cn(
						RAIL_ITEM_BASE,
						railItemSurface(false),
						updateCount === 0 && "mt-auto",
					)}
					aria-label={settingsLabel}
					onClick={onOpenSettings}
				>
					<Settings className={RAIL_ICON_SIZE} />
				</button>
			</Titled>
		</div>
	);
}
