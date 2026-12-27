import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import { sidebarSectionLabelTone } from "@/components/sidebar/SidebarItems";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useWorkMessageSearch } from "@/components/work/useWorkMessageSearch";
import { rowTime } from "@/components/work/WorkConversationRow";
import { t } from "@/lib/i18n";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { directConversations, useDirectConversations } from "@/lib/team/direct/appDirectConversations";
import { conversationKey } from "@/lib/team/teamModel";
import { cn } from "@/lib/utils";
import { workRowProvider } from "@/lib/work/conversationList";
import { messageExcerpt } from "@/lib/work/messageExcerpt";

const computerName = (source: { server?: string }) => source.server ?? t("common.backend.thisComputer");

/** The messages search found (#3270): whose conversation each is in, where
 * that agent works, when it was said, and the words around the match. Under
 * them, which computers were not searched. */
export function WorkMessageMatches({
	every,
	nameOf,
	projectOf,
	shortId,
	noAgents,
	onSelectRow,
}: {
	every: readonly WorkRow[];
	nameOf(row: WorkRow): string;
	projectOf(row: WorkRow): { name: string } | undefined;
	shortId(id: string): string;
	/** The same words found no agent. */
	noAgents: boolean;
	onSelectRow(row: WorkRow): void;
}) {
	const { sources } = useDirectConversations();
	const found = useWorkMessageSearch(sources);
	if (!found) return null;
	// The query and what it found stay in the list, to go back to.
	const open = (row: WorkRow, seq: number) => {
		onSelectRow(row);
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
	// Agents that read alike are told apart by their conversations' ids, also
	// where the words were found with only one of them.
	const labels = new Map<string, number>();
	for (const row of rows.values()) {
		const label = `${nameOf(row)}\n${placeOf(row)}`;
		labels.set(label, (labels.get(label) ?? 0) + 1);
	}
	const notes = [
		...(hits.length > 0 && found.more ? [t("work.search.more")] : []),
		...found.missed.map(({ source, why }) =>
			t(why === "old" ? "work.search.old" : "work.search.unreachable", { computer: computerName(source) }),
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
							const same = (labels.get(`${name}\n${place}`) ?? 0) > 1;
							const [before = "", after = ""] =
								message.shownAs === "local" ? t("work.conversations.yours", { text: "\n" }).split("\n") : [];
							const where = [place, same ? shortId(message.conversation) : ""].filter(Boolean).join(" · ");
							return (
								<li key={`${key} ${message.seq}`} className="[content-visibility:auto] [contain-intrinsic-size:auto_62px]">
									<button
										type="button"
										data-slot="work-message-match"
										className="flex w-full min-w-0 items-start gap-2 rounded-md px-2 py-1.5 text-left transition-colors duration-150 outline-none hover:bg-glass-tint-hover focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring"
										onClick={() => open(row, message.seq)}
									>
										<AgentActivityGlyph agent size={14} provider={workRowProvider(row)} className="h-4 items-center" />
										<span className="flex min-w-0 flex-1 flex-col gap-0.5">
											<span className="flex min-w-0 items-center gap-1.5">
												<span className="min-w-0 flex-1 truncate text-xs text-foreground/90">{name}</span>
												<time className="shrink-0 text-meta text-muted-foreground tabular-nums">
													{rowTime(message.createdAtMs, Date.now())}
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
