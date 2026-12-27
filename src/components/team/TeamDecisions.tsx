import { Check, X } from "lucide-react";
import { Popover } from "radix-ui";
import { createContext, type ReactNode, useContext, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useOptionalTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { IconButton } from "@/components/ui/icon-button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { t } from "@/lib/i18n";
import {
	type HeldDecisions,
	type ProjectDecisions,
	projectName,
	type TeamDecision,
} from "@/lib/team/projectDecisions";
import { type ConversationKey, conversationOf, type TeamNotice } from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";
import { dayLabel } from "@/lib/team/teamTime";
import { MENU_SIDE_OFFSET } from "@/lib/ui/menuSurface";
import { closeWebViewMenu } from "@/lib/ui/webViewMenu";
import { cn } from "@/lib/utils";

const TeamDecisionsContext = createContext<ProjectDecisions | undefined>(undefined);

/** What the person decided for each project, where the backend keeps it:
 * without it, nothing under it offers to keep an answer. */
export function TeamDecisionsProvider({
	decisions,
	children,
}: {
	decisions: ProjectDecisions | undefined;
	children: ReactNode;
}) {
	return <TeamDecisionsContext.Provider value={decisions}>{children}</TeamDecisionsContext.Provider>;
}

const NOTHING = () => () => {};

/** The project's list as last read, read once for whoever shows it. */
function useHeldDecisions(project: string): { decisions?: ProjectDecisions; held?: HeldDecisions } {
	const decisions = useContext(TeamDecisionsContext);
	const held = useSyncExternalStore(decisions?.subscribe ?? NOTHING, () => decisions?.held(project));
	useEffect(() => decisions?.ensure(project), [decisions, project]);
	return { decisions, held };
}

/** The quiet line under a question the person answered on its card (#2846):
 * one click keeps the answer for every agent of the project, and the line
 * then says where it is kept, with the way to take it back. */
export function TeamKeepDecided({
	conversation,
	seq,
	project,
}: {
	conversation: ConversationKey;
	seq: number;
	project: string;
}) {
	const { decisions, held } = useHeldDecisions(project);
	// Kept from this line, this time: Undo takes back only that.
	const [kept, setKept] = useState<number>();
	// The oldest decision that keep let go: it stays gone after Undo, so the
	// line keeps naming it.
	const [left, setLeft] = useState<TeamDecision>();
	const [busy, setBusy] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	// The list opened from the line stays while it is open, even once its
	// own decision was taken away there.
	const [listing, setListing] = useState(false);
	// Nothing until the list was read: a kept answer never offers itself first.
	if (!decisions || !held) return null;
	const { conversation: id } = conversationOf(conversation);
	// The backend's list says what stands; nothing this line remembers does.
	const number = held.decisions?.find((each) => each.conversation === id && each.seq === seq)?.number;
	const mine = kept !== undefined && kept === number;
	// Kept, and the list could not be read back to show it.
	const said = notice ?? (kept !== undefined && number === undefined ? held.notice : undefined);
	const name = projectName(project);
	const keep = () => {
		setBusy(true);
		setNotice(undefined);
		void settle(() => decisions.keep(id, seq, project)).then((outcome) => {
			setBusy(false);
			if (outcome.taken) {
				setKept(outcome.number);
				setLeft(outcome.left);
			} else setNotice(outcome.notice);
		});
	};
	const undo = () => {
		if (number === undefined) return;
		setBusy(true);
		setNotice(undefined);
		void settle(() => decisions.remove({ number, project })).then((outcome) => {
			setBusy(false);
			if (outcome.taken) setKept(undefined);
			else setNotice(outcome.notice);
		});
	};
	return (
		<div data-slot="team-keep-decided" className="flex flex-col gap-0.5 text-muted-foreground">
			{number === undefined && !listing ? (
				<button
					type="button"
					disabled={busy}
					onClick={keep}
					className={cn(QUIET, "self-start")}
				>
					{t("team.decisions.keep")}
				</button>
			) : (
				<p className="m-0 flex flex-wrap items-baseline gap-x-1.5">
					<Check aria-hidden="true" className="size-3 shrink-0 translate-y-0.5" />
					<TeamDecided project={project} open={listing} onOpenChange={setListing}>
						<button type="button" className={QUIET}>
							{t("team.decisions.kept", { project: name })}
						</button>
					</TeamDecided>
					{mine && (
						<>
							<span aria-hidden="true">·</span>
							<button type="button" disabled={busy} onClick={undo} className={QUIET}>
								{t("team.decisions.undo")}
							</button>
						</>
					)}
				</p>
			)}
			{left && <p className="m-0 line-clamp-2">{t("team.decisions.left", { question: left.question })}</p>}
			{said && <TeamInlineNotice notice={said} />}
		</div>
	);
}

/** A button that reads as words: the line's own, never a second card. */
const QUIET =
	"cursor-pointer rounded-sm text-[length:inherit] leading-[inherit] text-muted-foreground underline-offset-2 transition-colors outline-none hover:text-foreground hover:underline focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-default disabled:opacity-60 disabled:hover:no-underline";

/** What the person decided for `project`, opened from `children`: each
 * decision with who asked and when, and the way to take it away. Read
 * again each time it opens: another window may have changed it. Whoever
 * opens it keeps its trigger while it is open. */
function TeamDecided({
	project,
	open,
	onOpenChange,
	children,
}: {
	project: string;
	open: boolean;
	onOpenChange: (open: boolean) => void;
	children: ReactNode;
}) {
	const { decisions, held } = useHeldDecisions(project);
	const [trigger, setTrigger] = useState<HTMLElement | null>(null);
	const content = useRef<HTMLDivElement>(null);
	if (!decisions) return <>{children}</>;
	const name = projectName(project);
	const title = t("team.decisions.title", { project: name });
	return (
		<Popover.Root
			open={open}
			onOpenChange={(next) => {
				onOpenChange(next);
				if (next) void decisions.read(project);
			}}
		>
			<Popover.Trigger asChild ref={setTrigger}>
				{children}
			</Popover.Trigger>
			<Popover.Portal container={trigger?.ownerDocument.body}>
				<Popover.Content
					ref={content}
					data-slot="team-decided"
					aria-label={title}
					tabIndex={-1}
					// The list takes the focus, never its first ×: Enter there
					// would take a decision away.
					onOpenAutoFocus={(event) => {
						event.preventDefault();
						content.current?.focus();
					}}
					// It is drawn elsewhere, but its events still go up through
					// the message it opened from: a right click or a press here
					// is never one on that message.
					onContextMenu={(event) => {
						event.stopPropagation();
						closeWebViewMenu(event.nativeEvent);
					}}
					onPointerDown={(event) => event.stopPropagation()}
					side="bottom"
					align="start"
					sideOffset={MENU_SIDE_OFFSET}
					collisionPadding={8}
					className="z-50 flex w-88 max-w-[calc(100vw-16px)] origin-(--radix-popover-content-transform-origin) flex-col rounded-lg bg-popover text-xs text-popover-foreground shadow-menu inset-ring-1 inset-ring-border outline-none duration-150 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 motion-reduce:animate-none motion-reduce:transform-none motion-reduce:duration-0"
				>
					<header className="flex flex-col gap-0.5 px-3 pt-3 pb-2">
						<h3 className="m-0 text-xs font-medium text-foreground">{title}</h3>
						<p className="m-0 text-meta text-muted-foreground">{t("team.decisions.about", { project: name })}</p>
					</header>
					<DecidedRows decisions={decisions} held={held} name={name} />
				</Popover.Content>
			</Popover.Portal>
		</Popover.Root>
	);
}

function DecidedRows({
	decisions,
	held,
	name,
}: {
	decisions: ProjectDecisions;
	held: HeldDecisions | undefined;
	name: string;
}) {
	const [notice, setNotice] = useState<TeamNotice>();
	// Taken away here while the list is open: each stays in its place with
	// the way to keep it again, so one stray click is not final.
	const [removed, setRemoved] = useState<ReadonlyMap<number, TeamDecision>>(new Map());
	const shown = held?.notice ?? notice;
	// Nothing yet until the first read ends: never "nothing decided" first.
	if (!held) return null;
	const standing = (held.decisions ?? []).filter((each) => !removed.has(each.number));
	// The newest first: what was decided last is what one looks for.
	const rows = [...standing, ...removed.values()].sort((a, b) => b.number - a.number);
	const without = (number: number) => (before: ReadonlyMap<number, TeamDecision>) => {
		const next = new Map(before);
		next.delete(number);
		return next;
	};
	const remove = async (decision: TeamDecision) => {
		setNotice(undefined);
		setRemoved((before) => new Map(before).set(decision.number, decision));
		const outcome = await settle(() => decisions.remove(decision));
		if (outcome.taken) return;
		setRemoved(without(decision.number));
		setNotice(outcome.notice);
	};
	const keepAgain = async (decision: TeamDecision) => {
		setNotice(undefined);
		const outcome = await settle(() => decisions.keep(decision.conversation, decision.seq, decision.project));
		if (outcome.taken) setRemoved(without(decision.number));
		else setNotice(outcome.notice);
	};
	return (
		<div className="flex min-h-0 flex-col pb-1.5">
			{shown && (
				<div className="px-3 pb-2">
					<TeamInlineNotice notice={shown} />
				</div>
			)}
			{rows.length === 0 && !held.notice ? (
				<p className="m-0 px-3 pb-2 text-muted-foreground">{t("team.decisions.empty", { project: name })}</p>
			) : (
				<ScrollArea edgeFade viewportClassName="max-h-[min(26rem,55vh)]">
					<ul className="m-0 flex list-none flex-col p-0">
						{rows.map((decision) =>
							removed.has(decision.number) ? (
								<RemovedRow key={decision.number} onKeepAgain={() => keepAgain(decision)} />
							) : (
								<DecidedRow key={decision.number} decision={decision} onRemove={() => void remove(decision)} />
							),
						)}
					</ul>
				</ScrollArea>
			)}
		</div>
	);
}

function DecidedRow({ decision, onRemove }: { decision: TeamDecision; onRemove: () => void }) {
	const source = useOptionalTeamChannels();
	const agent = source?.snapshot.directory.get(decision.askedBy)?.name.trim();
	const day = dayLabel(decision.decidedAtMs, Date.now());
	const words = `team-decided-${decision.number}`;
	return (
		<li data-slot="team-decided-row" className="flex min-w-0 items-start gap-2 px-3 py-1.5">
			<div id={words} className="flex min-w-0 flex-1 flex-col gap-0.5">
				<p className="m-0 line-clamp-2 text-muted-foreground">{decision.question}</p>
				<p className="m-0 line-clamp-3 font-medium break-words text-foreground">{decision.answer}</p>
				<p className="m-0 text-meta text-muted-foreground">
					{agent ? t("team.decisions.asked", { agent, day }) : day}
				</p>
			</div>
			<IconButton title={t("team.decisions.remove")} aria-describedby={words} className="shrink-0" onClick={onRemove}>
				<X aria-hidden="true" />
			</IconButton>
		</li>
	);
}

/** A row taken away while the list is open, with the way to keep its answer
 * again. */
function RemovedRow({ onKeepAgain }: { onKeepAgain: () => Promise<void> }) {
	const [busy, setBusy] = useState(false);
	return (
		<li data-slot="team-decided-removed" className="flex items-baseline gap-1.5 px-3 py-1.5 text-muted-foreground">
			<span role="status">{t("team.decisions.removed")}</span>
			<span aria-hidden="true">·</span>
			<button
				type="button"
				disabled={busy}
				className={QUIET}
				onClick={() => {
					setBusy(true);
					void onKeepAgain().finally(() => setBusy(false));
				}}
			>
				{t("team.decisions.undo")}
			</button>
		</li>
	);
}

/** How many decisions stand for `project`, beside its name in a
 * conversation's head, which opens what was decided. Shown only while one
 * stands, or while its list is open. */
export function TeamDecidedCount({ project }: { project: string }) {
	const { held } = useHeldDecisions(project);
	const [open, setOpen] = useState(false);
	const standing = held?.decisions?.length ?? 0;
	if (standing === 0 && !open) return null;
	return (
		<TeamDecided project={project} open={open} onOpenChange={setOpen}>
			<button
				type="button"
				data-slot="team-decided-count"
				className="shrink-0 cursor-pointer rounded-sm text-meta text-muted-foreground transition-colors outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
			>
				{t("team.decisions.count", { n: standing })}
			</button>
		</TeamDecided>
	);
}
