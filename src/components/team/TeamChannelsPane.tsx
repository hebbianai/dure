import { Check, ChevronsUpDown, Hash, Lock, Plus } from "lucide-react";
import { type ReactNode, useId, useMemo } from "react";
import { SidebarScrollArea } from "@/components/ui/scroll-area";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamPrincipalMark } from "@/components/team/TeamPrincipalMark";
import { useChannelsSelection } from "@/components/team/useChannelsSelection";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import {
	conversationTitle,
	dmPartner,
	type TeamListedConversation,
} from "@/lib/team/teamModel";
import { cn } from "@/lib/utils";

/** The host counts mentions up to 100; more reads as "99+". */
const countText = (count: number) => (count > 99 ? "99+" : String(count));

function WorkspaceSwitcher() {
	const { snapshot } = useTeamChannels();
	const { organization, selectOrganization } = useChannelsSelection();
	const name = (id: string) => {
		const each = snapshot.organizations.find((org) => org.id === id);
		return each?.personal ? t("team.workspace.personal") : (each?.name ?? id);
	};
	const mentionsIn = (id: string) =>
		(snapshot.conversations[id] ?? []).reduce((sum, each) => sum + each.mentions, 0);
	if (!organization) return null;
	return (
		<DropdownMenu>
			<DropdownMenuTrigger asChild>
				<button
					type="button"
					aria-label={t("team.workspace.switch")}
					className="mx-1.5 mt-1 mb-1 flex h-8 min-w-0 items-center gap-1.5 rounded-md px-2 text-left outline-none hover:bg-glass-tint-hover focus-visible:ring-2 focus-visible:ring-ring/50 aria-expanded:bg-glass-tint-hover"
				>
					<span className="min-w-0 truncate text-xs font-semibold text-sidebar-foreground">
						{name(organization.id)}
					</span>
					<ChevronsUpDown aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
				</button>
			</DropdownMenuTrigger>
			<DropdownMenuContent align="start" className="min-w-56">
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
								<span className="font-mono text-meta text-status-warn">{countText(mentions)}</span>
							)}
						</DropdownMenuItem>
					);
				})}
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
	const { conversation, unread, mentions } = listed;
	const partner = dmPartner(snapshot, conversation);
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
				<TeamPrincipalMark principal={partner} />
			) : (
				<Glyph aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
			)}
			<span className="min-w-0 flex-1 truncate">{conversationTitle(snapshot, conversation)}</span>
			{mentions > 0 && (
				<span
					aria-label={t("team.sidebar.mentions", { count: mentions })}
					className="shrink-0 font-mono text-meta font-normal text-status-warn"
				>
					{countText(mentions)}
				</span>
			)}
		</button>
	);
}

function ConversationSection({
	label,
	action,
	empty,
	children,
}: {
	label: string;
	action?: ReactNode;
	empty?: string;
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
			{empty ? <p className="m-0 px-2 py-1 text-meta text-muted-foreground">{empty}</p> : children}
		</section>
	);
}

/** The Channels view's sidebar column: the workspace switcher with the
 * person's own first, then the organization's channels and direct
 * conversations, each with what is unread and how often the person is
 * mentioned there. */
export function TeamChannelsPane({ className }: { className?: string }) {
	const { snapshot, actions } = useTeamChannels();
	const { organization, listed, selected, select } = useChannelsSelection();
	const { channels, dms } = useMemo(() => {
		const byTitle = (a: TeamListedConversation, b: TeamListedConversation) =>
			conversationTitle(snapshot, a.conversation).localeCompare(
				conversationTitle(snapshot, b.conversation),
			);
		return {
			channels: listed.filter((each) => each.conversation.kind === "channel").sort(byTitle),
			dms: listed.filter((each) => each.conversation.kind === "dm").sort(byTitle),
		};
	}, [listed, snapshot]);
	const rows = (list: readonly TeamListedConversation[]) =>
		list.map((each) => (
			<ConversationRow
				key={each.conversation.id}
				listed={each}
				selected={each.conversation.id === selected?.conversation.id}
				onSelect={() => select(each.conversation.id)}
			/>
		));
	return (
		<nav
			data-slot="team-channels-pane"
			aria-label={t("team.title")}
			className={cn("flex min-h-0 min-w-0 flex-col", className)}
		>
			<WorkspaceSwitcher />
			<SidebarScrollArea
				edgeFade
				className="min-h-0 flex-1"
				// Radix's content wrapper is display:table, which would let a long
				// name widen the column instead of truncating.
				viewportClassName="pb-3 [&>div]:block! [&>div]:min-w-0"
			>
				<div className="px-1.5">
					<ConversationSection
						label={t("team.sidebar.channels")}
						empty={channels.length === 0 ? t("team.sidebar.noChannels") : undefined}
						action={
							organization && (
								<IconButton
									title={t("team.sidebar.createChannel")}
									className="opacity-0 group-hover/section:opacity-100 focus-visible:opacity-100"
									onClick={() => actions.createChannel(organization.id)}
								>
									<Plus aria-hidden="true" />
								</IconButton>
							)
						}
					>
						{rows(channels)}
					</ConversationSection>
					{dms.length > 0 && (
						<ConversationSection label={t("team.sidebar.directMessages")}>
							{rows(dms)}
						</ConversationSection>
					)}
				</div>
			</SidebarScrollArea>
		</nav>
	);
}
