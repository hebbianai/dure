import { useSurfaceCommit } from "@/components/common/usePageWork";
import {
	AtSign,
	Bot,
	Download,
	Ellipsis,
	Folder,
	GitBranch,
	History,
	LayoutGrid,
	MessagesSquare,
	Plug,
	Settings,
	Workflow,
} from "lucide-react";
import {
	type ComponentProps,
	type ComponentType,
	type ReactElement,
	type ReactNode,
	useMemo,
} from "react";
import { PluginMark } from "@/components/plugins/PluginMark";
import { usePluginPermissionWorkspace } from "@/components/plugins/usePluginPermissionWorkspace";
import { SshRailIcon } from "@/components/sidebar/RailIcons";
import { useRailViews } from "@/components/sidebar/useRailViews";
import { needYouOnly } from "@/lib/team/teamUnread";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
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
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import {
	pluginLocalizedText,
	type DurePluginViewContainer,
} from "@/lib/plugins/durePlugins";
import { pluginSidebarContainerKey } from "@/lib/plugins/pluginSidebarSelection";
import { isIssueTrackerPermissionEnabled } from "@/lib/plugins/issueTrackerClaimConfiguration";
import { pluginWorkspaceContext } from "@/lib/plugins/pluginWorkspace";
import {
	RAIL_ICON_SIZE,
	RAIL_ITEM_BASE,
	railItemSurface,
} from "@/lib/sidebar/railTone";
import {
	GITHUB_PLUGIN_ID,
	RAIL_VIEWS,
	type RailViewId,
} from "@/lib/sidebar/railViews";
import { cn } from "@/lib/utils";
import {
	dismissUpdateNotice,
	resurfaceUpdateNotices,
} from "@/lib/updates/updateNotice";
import { useUpdateNoticeSnapshot } from "@/lib/updates/useUpdateNoticeSnapshot";
import { showToast } from "@/lib/toast";
import { turnWorkPreview, useWorkPreview } from "@/lib/work/workPreview";
import { SIDEBAR_RAIL_WIDTH } from "@/lib/sidebar/windowSidebarState";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { isMainWindow } from "@/lib/workspace/window/windows";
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
	tag: AtSign,
	recovery: History,
	files: Folder,
	ssh: SshRailIcon,
	github: GitBranch,
	automations: Workflow,
	extension: Plug,
};

/** Plugins sits below the divider, after the plugins' own views. */
const BELOW_DIVIDER: ReadonlySet<RailViewId> = new Set(["extension"]);

function PluginRailItem({
	pluginId,
	children,
}: {
	pluginId: string;
	children: ReactNode;
}) {
	// GitHub needs no turning on; visibility grants no access.
	const alwaysVisible = pluginId === GITHUB_PLUGIN_ID;
	const focus = useStore((state) => state.focusCtx);
	const projects = useStore((state) => state.projects);
	const workspace = useMemo(
		() => pluginWorkspaceContext(focus, projects),
		[focus, projects],
	);
	const { permission } = usePluginPermissionWorkspace(
		!alwaysVisible && workspace?.source === "local"
			? { pluginId, workspaceRoot: workspace.root }
			: null,
	);
	// A bundled contribution is available to enable, not implicitly enabled.
	// Reuse the same native receipt as settings and tracker reads.
	return alwaysVisible || isIssueTrackerPermissionEnabled(permission)
		? children
		: null;
}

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
	activePluginContainerKey = null,
	onOpenPluginContainer,
}: {
	onOpenSettings: () => void;
	pluginContainers?: DurePluginViewContainer[];
	activePluginContainerKey?: string | null;
	onOpenPluginContainer?: (containerKey: string) => void;
}) {
	useSurfaceCommit("commit.rail");
	const sidebarOpen = useWindowSidebarStore((state) => state.open);
	const sidebarTab = useEffectiveSidebarTab();
	const setSidebarTab = useWindowSidebarStore((state) => state.setTab);
	const toggleSidebar = useWindowSidebarStore((state) => state.toggle);
	// The same needs-person map as Next up, the Dock badge and the Spaces
	// rollups, so the count never disagrees with the list it leads to: Work's
	// Needs you. Without Work (another window) it stays on Spaces.
	const needsPerson = useNeedsPerson();
	// Work belongs to the main window, like Next up: it reveals agents into
	// that window's Spaces, and only it observes attention for notifications.
	const attentionTab: RailViewId = isMainWindow() ? "work" : "spaces";
	// Unread direct messages and mentions: what alerts the person in
	// Channels, counted where they are elsewhere. What their agents told them
	// counts on Work, where the new screen reads it (#2970); without it, on
	// Channels. On Work an agent counts once: as unread when its words wait
	// unread, else as needing the person.
	const teamUnread = useTeamUnread();
	const workPreview = useWorkPreview();
	const agentsOnWork = attentionTab === "work" && workPreview;
	const attentionCount = agentsOnWork
		? needYouOnly(needsPerson.keys(), teamUnread)
		: needsPerson.size;
	const workUnread = agentsOnWork ? teamUnread.agents : 0;
	const channelsUnread = teamUnread.channels + (agentsOnWork ? 0 : teamUnread.agents);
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
	};
	// A view that counts something for the person keeps its icon on the rail.
	const waiting = new Set(
		RAIL_VIEWS.filter((view) => (railCounts[view.id]?.count ?? 0) > 0).map(
			(view) => view.id,
		),
	);
	const views = useRailViews({ pluginContainers, waiting });
	const language = useStore((state) => state.language);
	const lang = resolveLang(language);
	const updateNotices = useUpdateNoticeSnapshot();
	const updateCount = updateNotices.unresolvedCount;
	// The badge toggles the notice stack: with the cards already on screen a
	// click that only resurfaced them did nothing visible and read as broken
	// (owner report 2026-09-15); now it puts them away, and the next click
	// brings them back. Dismissing hides, it does not resolve — the count
	// stays until the update is acted on.
	const updateNoticesShown = updateNotices.notices.some(
		(notice) => !notice.dismissed,
	);
	const toggleUpdateNotices = () => {
		if (updateNoticesShown) {
			for (const notice of updateNotices.notices)
				dismissUpdateNotice(notice.sourceRef);
		} else {
			resurfaceUpdateNotices();
		}
	};
	const updateLabel = t("sidebar.rail.updatesNeedAction", {
		count: updateCount,
	});

	/** Opens a view; on the one already open, folds or unfolds the sidebar. */
	const openView = (id: RailViewId) => {
		if (sidebarTab === id) {
			toggleSidebar();
			return;
		}
		setSidebarTab(id);
		if (!sidebarOpen) toggleSidebar();
	};
	const openPluginView = (containerKey: string) => {
		if (sidebarTab === "plugin" && activePluginContainerKey === containerKey) {
			toggleSidebar();
			return;
		}
		onOpenPluginContainer?.(containerKey);
		setSidebarTab("plugin");
		if (!sidebarOpen) toggleSidebar();
	};
	/** "More" opens what it lists and keeps its icon on the rail. */
	const openFromMore = (key: string, open: () => void) => {
		views.keep(key);
		if (!sidebarOpen) toggleSidebar();
		open();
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
					onClick={(event) => {
						// The new Work screen, off in 0.2.x (#2863), is turned
						// on and off here, where nobody clicks by chance.
						if (id === "work" && event.altKey && event.shiftKey) {
							showToast(t(turnWorkPreview() ? "work.preview.on" : "work.preview.off"));
							return;
						}
						openView(id);
					}}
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
			<PluginRailItem
				key={containerKey}
				pluginId={contribution.plugin.manifest.id}
			>
				<RailHideMenu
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
						<PluginMark
							icon={contribution.container.icon}
							className={RAIL_ICON_SIZE}
						/>
					</RailButton>
				</RailHideMenu>
			</PluginRailItem>
		);
	};

	const placed = (place: "rail" | "more", below: boolean) =>
		RAIL_VIEWS.filter(
			(view) => views.place(view.id) === place && BELOW_DIVIDER.has(view.id) === below,
		);
	const pluginsPlaced = (place: "rail" | "more") =>
		pluginContainers.filter((contribution) => views.pluginPlace(contribution) === place);
	// The open view's icon may be off the rail (hidden while open, or saved
	// before it was): then "More", where it is listed, wears the chip.
	const openInMore =
		sidebarTab === "plugin"
			? pluginsPlaced("more").some(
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
		<DropdownMenuItem key={key} onSelect={() => openFromMore(key, open)}>
			{icon}
			{label}
		</DropdownMenuItem>
	);
	const moreViewItem = (view: (typeof RAIL_VIEWS)[number]) => {
		const Icon = RAIL_ICONS[view.id];
		return moreItem(view.id, <Icon className={RAIL_ICON_SIZE} />, view.label(), () =>
			setSidebarTab(view.id),
		);
	};
	const moreLabel = t("sidebar.rail.more");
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
			    rail's foot. A plugin view the workspace has not turned on draws
			    nothing, so with nothing after it the divider is alone and hides. */}
			<div className="flex flex-col items-center gap-1">
				<div className="my-2 h-px w-6 bg-glass-hairline only:hidden" />
				{pluginsPlaced("rail").map(pluginItem)}
				{placed("rail", true).map(viewItem)}
			</div>
			<DropdownMenu>
				<DropdownMenuTrigger asChild>
					<RailButton label={moreLabel} hint={moreLabel} selected={openInMore}>
						<Ellipsis className={RAIL_ICON_SIZE} />
					</RailButton>
				</DropdownMenuTrigger>
				<DropdownMenuContent side="right" align="start" className="w-auto min-w-44">
					{/* Alone only when every view is on the rail, or what is left
					    is a plugin view this workspace has not turned on. */}
					<DropdownMenuLabel className="hidden max-w-56 font-normal only:block">
						{t("sidebar.rail.moreEmpty")}
					</DropdownMenuLabel>
					{placed("more", false).map(moreViewItem)}
					{pluginsPlaced("more").map((contribution) => {
						const containerKey = pluginSidebarContainerKey(contribution);
						return (
							<PluginRailItem
								key={containerKey}
								pluginId={contribution.plugin.manifest.id}
							>
								{moreItem(
									containerKey,
									<PluginMark
										icon={contribution.container.icon}
										className={RAIL_ICON_SIZE}
									/>,
									pluginLocalizedText(contribution.container.title, lang),
									() => {
										onOpenPluginContainer?.(containerKey);
										setSidebarTab("plugin");
									},
								)}
							</PluginRailItem>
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
						onClick={toggleUpdateNotices}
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
			<Titled title={t("sidebar.rail.settings")} side="right">
				<button
					type="button"
					className={cn(
						RAIL_ITEM_BASE,
						railItemSurface(false),
						updateCount === 0 && "mt-auto",
					)}
					aria-label={t("sidebar.rail.settings")}
					onClick={onOpenSettings}
				>
					<Settings className={RAIL_ICON_SIZE} />
				</button>
			</Titled>
		</div>
	);
}
