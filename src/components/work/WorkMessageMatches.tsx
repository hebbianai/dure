import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import { sidebarSectionLabelTone } from "@/components/sidebar/SidebarItems";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useWorkMessageSearch } from "@/components/work/useWorkMessageSearch";
import { rowTime } from "@/components/work/WorkConversationRow";
import { currentLang, t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { directConversations, useDirectConversations } from "@/lib/team/direct/appDirectConversations";
import { conversationKey } from "@/lib/team/teamModel";
import { cn } from "@/lib/utils";
import { alikeAgentDetails, workRowProvider } from "@/lib/work/conversationList";
import { messageExcerpt } from "@/lib/work/messageExcerpt";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

const computerName = (source: { server?: string }) => source.server ?? t("common.backend.thisComputer");

/** The messages search found (#3270): whose conversation each is in, where
 * that agent works, when it was said, and the words around the match. Under
 * them, which computers were not searched. */
export function WorkMessageMatches({
	every,
	nameOf,
	projectOf,
	selected,
	noAgents,
	onSelectRow,
}: {
	every: readonly WorkRow[];
	nameOf(row: WorkRow): string;
	projectOf(row: WorkRow): { name: string } | undefined;
	/** The key of the row that shows. */
	selected: string | undefined;
	/** The same words found no agent. */
	noAgents: boolean;
	onSelectRow(row: WorkRow): void;
}) {
	const direct = useDirectConversations();
	const { sources } = direct;
	const found = useWorkMessageSearch(direct);
	const opened = useWorkConversationStore((state) => state.match);
	if (!found) return null;
	// The query and what it found stay in the list, to go back to.
	const open = (row: WorkRow, conversation: string, seq: number) => {
		onSelectRow(row);
		useWorkConversationStore.getState().selectMatch({ row: row.key, conversation, seq });
		const organization = row.direct && directConversations().workspaceOf(row.direct.source.profile)?.organization;
		if (row.direct && organization !== undefined)
			useChannelsView.getState().goToMessage(conversationKey(organization, row.direct.conversation), seq);
	};
	// Only what is in the list now: a workspace that is gone takes its words along.
	const rows = new Map(every.flatMap((row) => (row.direct ? [[row.direct.key, row] as const] : [])));
	const placeOf = (row: WorkRow) =>
		[projectOf(row)?.name, sources.length > 1 && row.direct ? computerName(row.direct.source) : undefined]
			.filter(Boolean)
			.join(" · ");
	const hits = found.hits.flatMap(({ key, message }) => {
		const row = rows.get(key);
		return row ? [{ key, message, row, name: nameOf(row), place: placeOf(row) }] : [];
	});
	// Also where the words were found with only one of those that read alike.
	const nowMs = Date.now();
	const details = alikeAgentDetails(
		[...rows].map(([key, row]) => ({
			key,
			reads: `${nameOf(row)}\n${placeOf(row)}`,
			branch: row.agent?.app.branch,
			worktreePath: row.agent?.app.worktreePath,
			startedAt: row.agent?.startedAt,
			lastMessageAt: row.agent ? undefined : row.direct?.newest.atMs,
		})),
		currentLang(),
		nowMs,
	);
	const detailOf = (key: string) => {
		const detail = details.get(key);
		if (!detail) return undefined;
		if ("where" in detail) return detail.where;
		if ("lastMessage" in detail) return t("work.search.lastMessage", { when: detail.lastMessage });
		return t("work.search.started", { when: momentLabel(detail.startedAt, nowMs) });
	};
	const notes = [
		...(hits.length > 0 && found.more ? [t("work.search.more")] : []),
		...found.missed.map(({ source, why }) =>
			t(`work.search.${why}`, { computer: computerName(source) }),
		),
	];
	return (
		<>
			{hits.length > 0 && (
				<section aria-label={t("work.search.messages")}>
					<h3 className={cn("px-3.5 pt-2 pb-1 text-xs font-medium", sidebarSectionLabelTone)}>
						{t("work.search.messages")}
					</h3>
					<ul className="flex flex-col gap-px px-1.5">
						{hits.map(({ key, message, row, name, place }) => {
							const picked = selected === row.key && opened?.conversation === key && opened.seq === message.seq;
							const [before = "", after = ""] =
								message.shownAs === "local" ? t("work.conversations.yours", { text: "\n" }).split("\n") : [];
							const where = [place, detailOf(key)].filter(Boolean).join(" · ");
							return (
								<li key={`${key} ${message.seq}`} className="[content-visibility:auto] [contain-intrinsic-size:auto_62px]">
									<button
										type="button"
										data-slot="work-message-match"
										aria-current={picked || undefined}
										className={cn(
											"flex w-full min-w-0 items-start gap-2 rounded-md px-2 py-1.5 text-left transition-colors duration-150 outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring",
											picked ? "bg-glass-tint-selected text-foreground" : "hover:bg-glass-tint-hover",
										)}
										onClick={() => open(row, key, message.seq)}
									>
										<AgentActivityGlyph agent size={14} provider={workRowProvider(row)} className="h-4 items-center" />
										<span className="flex min-w-0 flex-1 flex-col gap-0.5">
											<span className="flex min-w-0 items-center gap-1.5">
												<span className={cn("min-w-0 flex-1 truncate text-xs", picked ? "font-medium text-foreground" : "text-foreground/90")}>
													{name}
												</span>
												<time className="shrink-0 text-meta text-muted-foreground tabular-nums">
													{rowTime(message.createdAtMs, nowMs)}
												</time>
											</span>
											<span className="line-clamp-2 text-meta text-muted-foreground [overflow-wrap:anywhere]">
												{before}
												{messageExcerpt(message.body, found.text).map((part, index) =>
													part.match ? (
														<mark key={index} className="bg-transparent font-medium text-foreground">
															{part.text}
														</mark>
													) : (
														part.text
													),
												)}
												{after}
											</span>
											{where && <span className="text-meta text-muted-foreground [overflow-wrap:anywhere]">{where}</span>}
										</span>
									</button>
								</li>
							);
						})}
					</ul>
				</section>
			)}
			{noAgents && hits.length === 0 && !found.pending && (
				<p className="px-3.5 py-2 text-meta text-muted-foreground">{t("work.conversations.noMatches")}</p>
			)}
			{found.pending && (
				<p role="status" className="px-3.5 py-2 text-meta text-muted-foreground">
					{t("work.search.searching")}
				</p>
			)}
			{notes.map((note) => (
				<p key={note} role="status" className="px-3.5 py-1 text-meta text-muted-foreground [overflow-wrap:anywhere]">
					{note}
				</p>
			))}
		</>
	);
}
