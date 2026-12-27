import { Check, ChevronsUpDown, Hash, Lock, Plus } from "lucide-react";
import { type ReactNode, useId, useMemo, useState } from "react";
import { SidebarScrollArea } from "@/components/ui/scroll-area";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { useChannelsSelection } from "@/components/team/useChannelsSelection";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { IconButton } from "@/components/ui/icon-button";
import { Input } from "@/components/ui/input";
import { TeamName } from "@/components/team/TeamName";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { t } from "@/lib/i18n";
import {
	type ConversationKey,
	conversationTitle,
	dmPartner,
	type TeamListedConversation,
	type TeamNotice,
} from "@/lib/team/teamModel";
import { unmoved, useChannelsView } from "@/lib/team/channelsViewStore";
import { organizationControls } from "@/lib/team/grantedControls";
import { teamPrincipalLine } from "@/lib/team/principalLine";
import { settle } from "@/lib/team/teamNotices";
import { workspaceLabel } from "@/lib/team/workspaceLabel";
import { cn } from "@/lib/utils";
import { OPAQUE_SURFACE_CLASS } from "@/lib/ui/menuSurface";

/** The host counts mentions up to 100; more reads as "99+". */
const countText = (count: number) => (count > 99 ? "99+" : String(count));

function WorkspaceSwitcher({ menu }: { menu?: ReactNode }) {
	const { snapshot } = useTeamChannels();
	const { organization, selectOrganization } = useChannelsSelection();
	const name = (id: string) => {
		const each = snapshot.organizations.find((org) => org.id === id);
		return each ? workspaceLabel(each) : id;
	};
	const mentionsIn = (id: string) =>
		(snapshot.conversations.get(id) ?? []).reduce((sum, each) => sum + each.mentions, 0);
	if (!organization) return null;
	return (
		<DropdownMenu>
			<DropdownMenuTrigger asChild>
				<button
					type="button"
					className="mx-1.5 mt-1 mb-1 flex h-8 min-w-0 items-center gap-1.5 rounded-md px-2 text-left outline-none hover:bg-glass-tint-hover focus-visible:ring-2 focus-visible:ring-ring/50 aria-expanded:bg-glass-tint-hover"
				>
					<span className="min-w-0 truncate text-xs font-semibold text-sidebar-foreground">
						{name(organization.id)}
					</span>
					<span className="sr-only">{t("team.workspace.switch")}</span>
					<ChevronsUpDown aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
				</button>
			</DropdownMenuTrigger>
			<DropdownMenuContent align="start" className={cn(OPAQUE_SURFACE_CLASS, "min-w-56")}>
				{snapshot.organizations.map((each) => {
					const mentions = mentionsIn(each.id);
					return (
						<DropdownMenuItem key={each.id} onSelect={() => selectOrganization(each.id)}>
							<Check
								aria-hidden="true"
								className={cn("size-3.5", each.id !== organization.id && "invisible")}
							/>
							<span className="min-w-0 flex-1 truncate">{name(each.id)}</span>
							{mentions > 0 && each.id !== organization.id && (
								<span className="text-meta text-status-warn tabular-nums">{countText(mentions)}</span>
							)}
						</DropdownMenuItem>
					);
				})}
				{menu}
			</DropdownMenuContent>
		</DropdownMenu>
	);
}

function ConversationRow({
	listed,
	selected,
	onSelect,
}: {
	listed: TeamListedConversation;
	selected: boolean;
	onSelect(): void;
}) {
	const { snapshot } = useTeamChannels();
	const { organization } = useChannelsSelection();
	const { conversation, unread, mentions } = listed;
	const partner = dmPartner(snapshot, conversation);
	// In the person's own workspace a conversation of two is with an agent.
	const unnamed = organization?.personal ? "agent" : "someone";
	const Glyph = conversation.visibility === "private" ? Lock : Hash;
	return (
		<button
			type="button"
			aria-current={selected || undefined}
			className={cn(
				"flex h-7 w-full min-w-0 items-center gap-2 rounded-md px-2 text-left text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
				selected ? "bg-glass-tint-selected" : "hover:bg-glass-tint-hover",
				unread > 0 || selected
					? "font-medium text-sidebar-foreground"
					: "text-muted-foreground",
			)}
			onClick={onSelect}
		>
			{conversation.kind === "dm" ? (
				<TeamAvatar principal={partner} unnamed={unnamed} size={16} />
			) : (
				<Glyph aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
			)}
			<span className="min-w-0 flex-1 truncate">
				<TeamName name={conversationTitle(snapshot, conversation)} unnamed={unnamed} />
				{unread > 0 && <span className="sr-only">, {t("team.sidebar.unread")}</span>}
			</span>
			{mentions > 0 && (
				<span
					aria-label={t("team.sidebar.mentions", { count: mentions })}
					className="shrink-0 text-meta font-normal text-status-warn tabular-nums"
				>
					{countText(mentions)}
				</span>
			)}
		</button>
	);
}

/** A section's `+`: shown while the pointer is on the section or the
 * control has focus, so it is there when wanted and quiet otherwise. */
const SECTION_ACTION =
	"opacity-0 group-hover/section:opacity-100 focus-visible:opacity-100 aria-expanded:opacity-100";

/** Start a direct conversation: the organization's people and agents. */
function StartDirectMessage({
	organization,
	onOpened,
	onRefused,
}: {
	organization: string;
	/** `here`: the person is still where they asked (`unmoved`). */
	onOpened(conversation: ConversationKey, here: boolean): void;
	onRefused(notice: TeamNotice): void;
}) {
	const { snapshot, actions } = useTeamChannels();
	const candidates = (snapshot.organizationMembers.get(organization) ?? []).flatMap((id) => {
		const principal = snapshot.directory.get(id);
		return principal && id !== snapshot.viewer ? [principal] : [];
	});
	return (
		<DropdownMenu>
			<DropdownMenuTrigger asChild>
				<IconButton title={t("team.sidebar.startDirectMessage")} className={SECTION_ACTION}>
					<Plus aria-hidden="true" />
				</IconButton>
			</DropdownMenuTrigger>
			<DropdownMenuContent
				align="start"
				className={cn(OPAQUE_SURFACE_CLASS, "max-h-80 min-w-56 overflow-y-auto")}
			>
				{candidates.map((principal) => (
					<DropdownMenuItem
						key={principal.id}
						onSelect={() => {
							const here = unmoved();
							void settle(() => actions.openDirectMessage(organization, principal.id)).then(
								(outcome) =>
									outcome.taken ? onOpened(outcome.conversation, here()) : onRefused(outcome.notice),
							);
						}}
					>
						<TeamAvatar principal={principal} size={16} />
						<span className="min-w-0 flex-1 truncate">{principal.name}</span>
						<span className="shrink-0 text-meta text-muted-foreground">
							{teamPrincipalLine(
								snapshot,
								principal,
								snapshot.organizations.find((each) => each.id === organization),
							)}
						</span>
					</DropdownMenuItem>
				))}
			</DropdownMenuContent>
		</DropdownMenu>
	);
}

/** The new-channel field under Channels: a name and whether only those
 * added may join, sent as the core's `CreateChannel`. The client id is kept
 * while the field is open, so sending again names the same channel. */
function NewChannelField({
	organization,
	onCreated,
	onClose,
}: {
	organization: string;
	/** `here`: the person is still where they asked (`unmoved`). */
	onCreated(conversation: ConversationKey, here: boolean): void;
	onClose(): void;
}) {
	const { actions } = useTeamChannels();
	const [name, setName] = useState("");
	const [isPrivate, setPrivate] = useState(false);
	const [clientId] = useState(() => crypto.randomUUID());
	const [busy, setBusy] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	const create = async () => {
		const trimmed = name.trim();
		if (!trimmed || busy) return;
		setBusy(true);
		const { creatingChannel, channelMade } = useChannelsView.getState();
		const here = unmoved();
		const outcome = await settle(() =>
			actions.createChannel(organization, {
				name: trimmed,
				visibility: isPrivate ? "private" : "open",
				clientId,
			}),
		);
		setBusy(false);
		if (!outcome.taken) return setNotice(outcome.notice);
		channelMade(creatingChannel);
		onCreated(outcome.conversation, here());
	};
	return (
		<form
			className="flex flex-col gap-1 px-1 pb-1"
			onSubmit={(event) => {
				event.preventDefault();
				void create();
			}}
		>
			<div className="flex items-center gap-1">
				<Input
					autoFocus
					value={name}
					maxLength={80}
					readOnly={busy}
					aria-label={t("team.sidebar.channelName")}
					placeholder={t("team.sidebar.channelNamePlaceholder")}
					className="h-7 min-w-0 flex-1 text-xs"
					onChange={(event) => {
						setName(event.target.value);
						setNotice(undefined);
					}}
					onKeyDown={(event) => {
						if (event.key === "Escape") {
							event.preventDefault();
							onClose();
						}
					}}
				/>
				<IconButton
					title={t("team.sidebar.privateChannel")}
					pressed={isPrivate}
					onClick={() => setPrivate(!isPrivate)}
				>
					<Lock aria-hidden="true" />
				</IconButton>
			</div>
			{notice && <TeamInlineNotice notice={notice} />}
		</form>
	);
}

function ConversationSection({
	label,
	action,
	children,
}: {
	label: string;
	action?: ReactNode;
	children: ReactNode;
}) {
	const id = useId();
	return (
		<section aria-labelledby={id} className="pb-2">
			<div className="group/section flex h-7 items-center pr-1 pl-2">
				<h3 id={id} className="m-0 min-w-0 flex-1 truncate text-meta font-medium text-muted-foreground">
					{label}
				</h3>
				{action}
			</div>
			{children}
		</section>
	);
}

/** The Channels view's sidebar column: the workspace switcher with the
 * person's own first, then the organization's channels and direct
 * conversations, each with what is unread and how often the person is
 * mentioned there. `menu` adds to the switcher's menu and `rows` go above
 * the conversations, for whoever mounts the view to compose in. */
export function TeamChannelsPane({
	className,
	paused = false,
	menu,
	rows: aboveConversations,
}: {
	className?: string;
	/** Team chat is off on this computer: only the workspaces are named. The
	 * main area says it, and turns it on. */
	paused?: boolean;
	menu?: ReactNode;
	rows?: ReactNode;
}) {
	const { snapshot } = useTeamChannels();
	const { organization, listed, selected, select, creatingChannel, setCreatingChannel } =
		useChannelsSelection();
	// A host answers when it does: by then the person may be elsewhere, and
	// this pane another one. They are not taken back, and a refusal is told
	// where it was asked, whatever another workspace's host answers.
	const [dmNotices, setDmNotices] = useState<ReadonlyMap<string, TeamNotice>>(new Map());
	const setDmNotice = (asked: string, notice: TeamNotice | undefined) =>
		setDmNotices((notices) => {
			const next = new Map(notices);
			if (notice) next.set(asked, notice);
			else next.delete(asked);
			return next;
		});
	const dmNotice = organization && dmNotices.get(organization.id);
	const may = organizationControls(organization?.granted ?? []);
	const { channels, dms } = useMemo(() => {
		const byTitle = (a: TeamListedConversation, b: TeamListedConversation) =>
			(conversationTitle(snapshot, a.conversation) ?? "").localeCompare(
				conversationTitle(snapshot, b.conversation) ?? "",
			);
		return {
			channels: listed.filter((each) => each.conversation.kind === "channel").sort(byTitle),
			dms: listed.filter((each) => each.conversation.kind === "dm").sort(byTitle),
		};
	}, [listed, snapshot]);
	const rows = (list: readonly TeamListedConversation[]) =>
		list.map((each) => (
			<ConversationRow
				key={String(each.key)}
				listed={each}
				selected={each.key === selected?.key}
				onSelect={() => select(each.key)}
			/>
		));
	return (
		<nav
			data-slot="team-channels-pane"
			aria-label={t("team.title")}
			className={cn("flex min-h-0 min-w-0 flex-col", className)}
		>
			<WorkspaceSwitcher menu={menu} />
			<SidebarScrollArea
				edgeFade
				className="min-h-0 flex-1"
				// Radix's content wrapper is display:table, which would let a long
				// name widen the column instead of truncating.
				viewportClassName="pb-3 [&>div]:block! [&>div]:min-w-0"
			>
				{aboveConversations}
				{/* Before any workspace there is nothing to section. */}
				{organization && !paused && (
					<div className="px-1.5">
						<ConversationSection
							label={t("team.sidebar.channels")}
							action={
								may.createChannel && (
									<IconButton
										title={t("team.sidebar.createChannel")}
										pressed={creatingChannel}
										className={cn(SECTION_ACTION, creatingChannel && "opacity-100")}
										onClick={() => setCreatingChannel(!creatingChannel)}
									>
										<Plus aria-hidden="true" />
									</IconButton>
								)
							}
						>
							{may.createChannel && creatingChannel && (
								<NewChannelField
									key={organization.id}
									organization={organization.id}
									onClose={() => setCreatingChannel(false)}
									onCreated={(conversation, here) => {
										if (here) select(conversation);
									}}
								/>
							)}
							{rows(channels)}
						</ConversationSection>
						{/* In the personal workspace, while it has none: nothing goes
						    there yet (#2651). */}
						{!(organization.personal && dms.length === 0 && !dmNotice) && (
							<ConversationSection
								label={t("team.sidebar.directMessages")}
								action={
									may.openDirectMessage && (
										<StartDirectMessage
											organization={organization.id}
											onRefused={(notice) => setDmNotice(organization.id, notice)}
											onOpened={(conversation, here) => {
												if (!here) return;
												setDmNotice(organization.id, undefined);
												select(conversation);
											}}
										/>
									)
								}
							>
								{dmNotice && (
									<div className="px-2 pb-1">
										<TeamInlineNotice notice={dmNotice} />
									</div>
								)}
								{rows(dms)}
							</ConversationSection>
						)}
					</div>
				)}
			</SidebarScrollArea>
		</nav>
	);
}
