import type { KeyboardEvent, MouseEvent, ReactNode } from "react";
import {
	ActivityDot,
	activityLabel,
	agentTurnStateLabel,
} from "@/components/agents/StatusBits";
import { useNowTick } from "@/components/spaces/useNowTick";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import type { RecoveryHold } from "@/lib/agents/accountRecoveryContract";
import type {
	AgentRecoveryNote,
	AgentRowActivity,
	AgentRowManagedSummary,
	AgentRowModel,
	AgentRowStatus,
	TerminalWaitReason,
} from "@/lib/agents/agentRowModel";
import { restingText } from "@/lib/agents/restingWords";
import { currentLang, t } from "@/lib/i18n";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { formatRelativeAge } from "@/lib/ui/relativeAge";
import { type PickedRun, pickedRowSurface } from "@/lib/ui/rowPicks";
import { cn } from "@/lib/utils";
import { requestHeldDraftReview } from "@/lib/workspace/pane/paneHeldDraft";

const STATUS_LABEL: Record<
	Exclude<AgentRowStatus["kind"], "held_prompts">,
	() => string
> = {
	approval: () => activityLabel("blocked"),
	input: () => activityLabel("input"),
	sign_in: () => activityLabel("signedOut"),
	error: () => agentTurnStateLabel("error"),
	unexpected_exit: () => t("agents.row.unexpectedExit"),
	sign_in_exit: () => t("agents.row.signInExit"),
	start_failed: () => t("work.conversations.notStarted"),
	folder_trust: () => t("work.conversations.folderWaits"),
	result: () => t("agents.row.result"),
};

function agentRowStatusLabel(status: AgentRowStatus): string {
	if (status.kind === "held_prompts") {
		return status.count === 1
			? t("agents.row.heldPrompts.one")
			: t("agents.row.heldPrompts.other", { n: status.count });
	}
	return STATUS_LABEL[status.kind]();
}

/** What an agent's recovery does by itself, in the words every list of
 * agents uses: when it continues after its usage limit resets, that it is
 * switching account, that it rests and for how long, or that a limit nothing continues stopped it and when
 * that resets; undefined when the note says none. */
export function agentRecoveryText(
	note: AgentRecoveryNote,
	nowMs?: number,
): string | undefined {
	if (note.switchingAccount) return t("agents.row.switchingAccount");
	if (note.restingSinceMs !== undefined)
		return restingText(note.restingSinceMs, nowMs);
	if (note.limitResetsAtMs !== undefined) {
		return t("agents.row.limitReached", {
			time: clockTimeLabel(note.limitResetsAtMs, currentLang(), nowMs),
		});
	}
	if (note.continuesAtMs === undefined) return undefined;
	if (note.fault?.unreached) return t("agents.row.waitsForProvider");
	const time = clockTimeLabel(note.continuesAtMs, currentLang(), nowMs);
	// The time leads and the reason comes last, so a narrow row cuts the
	// reason, never the time, whatever the account's name.
	return note.heldReason
		? t(HELD_ROW_TEXT[note.heldReason], {
				account: note.heldAccount ?? t("common.default"),
				time,
			})
		: t("agents.row.continuesAt", { time });
}

/** Why recovery keeps a waiting agent on its account, in a row's words. */
const HELD_ROW_TEXT: Readonly<Record<RecoveryHold, string>> = {
	pinned: "agents.row.heldPinned",
	unlisted: "agents.row.heldUnlisted",
	outside_group: "agents.row.heldOutsideGroup",
	other_organization: "agents.row.heldOtherOrganization",
	project_accounts: "agents.row.heldProjectAccounts",
};

/** What a program waits on in its terminal, in Dure's words, by the name
 * its report reads by when it gives one. */
const TERMINAL_WAIT_TEXT: Readonly<
	Record<TerminalWaitReason, { readonly named: string; readonly unnamed: string }>
> = {
	dialog: {
		named: "agents.row.terminalWait.dialog",
		unnamed: "agents.row.terminalWait.dialogUnnamed",
	},
	permission: {
		named: "agents.row.terminalWait.permission",
		unnamed: "agents.row.terminalWait.permissionUnnamed",
	},
	question: {
		named: "agents.row.terminalWait.question",
		unnamed: "agents.row.terminalWait.questionUnnamed",
	},
	auth: {
		named: "agents.row.terminalWait.auth",
		unnamed: "agents.row.terminalWait.authUnnamed",
	},
	// Only Claude asks it, so the sentence names it itself.
	code_mode: {
		named: "agents.row.terminalWait.codeMode",
		unnamed: "agents.row.terminalWait.codeMode",
	},
	start: {
		named: "agents.row.terminalWait.start",
		unnamed: "agents.row.terminalWait.start",
	},
};

/** The activity in words, with a program's own words as a quiet second
 * line. Program text never reads as Dure's: it is quoted under Dure's line,
 * or attributed. A prompt is labelled as what was asked, so it never reads
 * as the agent's own words. A `count` stands after the text and is never
 * cut with it, such as how many more questions there are. */
function activityText(activity: AgentRowActivity): {
	readonly text: string;
	readonly count?: string;
	readonly quote?: string;
} {
	switch (activity.kind) {
		case "approval":
			return {
				text: activity.summary
					? t("agents.row.approvalWithSummary", {
							tool: activity.toolName,
							summary: activity.summary,
						})
					: t("agents.row.approval", { tool: activity.toolName }),
			};
		case "question":
			return {
				text: t("agents.row.asks", { question: activity.question }),
				...(activity.more > 0
					? { count: t("agents.row.asksMore", { n: activity.more }) }
					: {}),
			};
		case "terminal_wait": {
			const copy = TERMINAL_WAIT_TEXT[activity.reason];
			return {
				text: activity.app
					? t(copy.named, { app: activity.app })
					: t(copy.unnamed),
				...(activity.message
					? { quote: t("agents.row.programQuote", { message: activity.message }) }
					: {}),
			};
		}
		case "program_failure":
			return {
				text: activity.app
					? t("agents.row.programMessageFromApp", {
							app: activity.app,
							message: activity.message,
						})
					: t("agents.row.programMessageFromProgram", {
							message: activity.message,
						}),
			};
		case "asked":
			return { text: t("agents.row.asked", { prompt: activity.text }) };
	}
}

/** How many agents a person is needed for, in the words every summary of
 * several agents uses. */
export function managedNeedYouText(count: number): string {
	return count === 1
		? t("agents.row.managedNeedYou.one")
		: t("agents.row.managedNeedYou.other", { n: count });
}

/** What an agent manages, in one line: the same words on its row and on its
 * team line. */
export function agentRowManagedText(managed: AgentRowManagedSummary): string {
	return [
		t("agents.row.manages", { n: managed.count }),
		managed.needsPerson > 0
			? managedNeedYouText(managed.needsPerson)
			: undefined,
		managed.working > 0
			? t("agents.row.managedWorking", { n: managed.working })
			: undefined,
	]
		.filter(Boolean)
		.join(" · ");
}

export type AgentRowVariant = "list" | "compact" | "card" | "line";

/** The variants that lay a row out over several lines. */
type AgentListRowVariant = Exclude<AgentRowVariant, "line">;

/** A list row that holds the agents it manages, as a tree does: whether it
 * shows them, and the person opening or closing it. */
interface AgentRowManagedFold {
	readonly open: boolean;
	readonly onOpenChange: (open: boolean) => void;
}

/** How many lines the activity takes in each variant that shows it. */
const ACTIVITY_CLAMP: Record<AgentListRowVariant, string> = {
	list: "line-clamp-2",
	compact: "line-clamp-1",
	card: "line-clamp-3",
};

/** One agent, the same way in every list. `list` is a row in a menu or side
 * list, `compact` is a list row that shares its column with more below it
 * (a Work detail's managed agents), so its activity keeps to one line, `card`
 * stands in for a pane too small for its terminal, and `line` is a single
 * line inside another agent's conversation. Selecting is the caller's: the
 * row itself mounts nothing and acknowledges nothing. */
export function AgentRow({
	row,
	variant = "list",
	selected = false,
	picked,
	onSelect,
	name,
	actions,
	managedFold,
}: {
	row: AgentRowModel;
	variant?: AgentRowVariant;
	/** The row a list shows in detail beside it (the Work view). */
	selected?: boolean;
	/** Where it sits among the rows a list picked to act on together
	 * (rowPicks.ts); absent when it is not picked. */
	picked?: PickedRun;
	/** A card's controls, at its trailing edge beside the title. They use the
	 * card's top corner, not a line of their own. Cards only. */
	actions?: ReactNode;
	/** On a list or compact row that manages agents: its chevron, in the
	 * leading column on the line that says what it manages, opens and closes
	 * them. */
	managedFold?: AgentRowManagedFold;
} & (
	| {
			onSelect?: (agentId: string, event: MouseEvent<HTMLButtonElement>) => void;
			name?: never;
	  }
	| {
			onSelect?: never;
			/** What the title line shows in place of the title's text: a control
			 * of its own, such as the Work card's in-place rename
			 * (AgentNameEdit). A row that holds a control is no button, so it
			 * takes no onSelect. */
			name?: ReactNode;
	  }
)) {
	const now = useNowTick();
	// Why the row is listed. A card stands in for a whole pane, so without
	// a reason it still says what its dot shows, in words. An error a
	// limit caused says which, and when it resets.
	const statusWords =
		row.status &&
		!(row.status.kind === "error" && row.limitResetsAtMs !== undefined)
			? row.status.kind === "error" && row.dot.state === "limit"
				? activityLabel("limit")
				: agentRowStatusLabel(row.status)
			: (agentRecoveryText(row, now) ??
				(variant === "card" && row.dot.state && !row.dot.unnamed
					? agentTurnStateLabel(row.dot.state)
					: undefined));
	const meta = [
		statusWords,
		row.sinceMs === undefined ? undefined : formatRelativeAge(row.sinceMs, now),
		...row.context,
	]
		.filter(Boolean)
		.join(" · ");
	const path = row.path?.join(" › ");
	const managed = row.managed ? agentRowManagedText(row.managed) : undefined;
	const activity = row.activity ? activityText(row.activity) : undefined;
	// A row that says unsent text holds messages opens them in the agent's
	// pane: the text and the Send and Clear actions are there.
	const select = onSelect
		? (event: MouseEvent<HTMLButtonElement>) => {
				if (row.status?.kind === "held_prompts")
					requestHeldDraftReview(row.agentId);
				onSelect(row.agentId, event);
			}
		: undefined;
	const dot = (
		<ActivityDot
			activity={row.dot.state}
			unread={row.dot.unread}
			decorative={row.dot.unnamed || Boolean(statusWords)}
		/>
	);

	if (variant === "line") {
		const trailing = [meta, managed].filter(Boolean).join(" · ");
		return (
			<AgentRowRoot
				onPress={select}
				data-variant="line"
				className={cn(
					"flex w-full min-w-0 items-center gap-2 rounded-md px-1.5 py-1 text-left text-meta leading-4 outline-none focus-visible:inset-ring-1 focus-visible:inset-ring-ring",
					select && "hover:bg-glass-tint-hover",
				)}
			>
				{dot}
				{path && (
					<span className="min-w-0 shrink truncate text-muted-foreground">
						{path} ›
					</span>
				)}
				<span className={titleClass(name)}>{name ?? row.title}</span>
				{trailing && (
					<span className="min-w-0 shrink truncate text-muted-foreground">
						{trailing}
					</span>
				)}
			</AgentRowRoot>
		);
	}

	const card = variant === "card";
	const rowElement = (
		<AgentRowRoot
			onPress={select}
			data-variant={variant}
			data-agent-row-key={row.agentId}
			aria-current={selected ? "true" : undefined}
			data-picked={picked}
			className={cn(
				"flex w-full min-w-0 items-start gap-2 text-left outline-none focus-visible:inset-ring-1 focus-visible:inset-ring-ring",
				card
					? "rounded-lg p-3"
					: cn(
							"rounded-md px-2 py-1.5",
							picked
								? pickedRowSurface(picked)
								: selected
									? "bg-glass-tint-selected"
									: select && "hover:bg-glass-tint-hover",
						),
			)}
		>
			<span className="flex h-4 shrink-0 items-center">{dot}</span>
			<span
				className={cn(
					"flex min-w-0 flex-1 flex-col gap-0.5",
					card && CARD_FIRST_LINE_CLEARANCE,
				)}
			>
				{path && (
					<span className="truncate text-meta leading-4 text-muted-foreground">
						{path}
					</span>
				)}
				<span className="flex min-w-0 items-center gap-2">
					<span
						className={cn(
							titleClass(name),
							card ? "text-sm leading-5" : "text-xs leading-4",
						)}
					>
						{name ?? row.title}
					</span>
				</span>
				{meta && (
					<span className="truncate text-meta leading-4 text-muted-foreground">
						{meta}
					</span>
				)}
				{managed && (
					<span className="truncate text-meta leading-4 text-muted-foreground">
						{managed}
					</span>
				)}
				{activity && (
					<span className="flex min-w-0 items-end gap-1 text-meta leading-4 text-muted-foreground">
						<span
							className={cn(
								"min-w-0 [overflow-wrap:anywhere]",
								// Dure's own words for the wait: a narrow card shows all.
								!(card && row.activity?.kind === "terminal_wait") &&
									ACTIVITY_CLAMP[variant],
							)}
						>
							{activity.text}
						</span>
						{activity.count && (
							<span className="shrink-0">{activity.count}</span>
						)}
					</span>
				)}
				{activity?.quote && (
					<span className="truncate text-meta leading-4 text-muted-foreground/70">
						{activity.quote}
					</span>
				)}
			</span>
		</AgentRowRoot>
	);
	if (card) {
		return <AgentCardFrame actions={actions}>{rowElement}</AgentCardFrame>;
	}
	if (!managedFold || !row.managed) return rowElement;
	// The lines above the managed one: the path, the title and the meta.
	const linesAbove = (path ? 1 : 0) + 1 + (meta ? 1 : 0);
	return (
		<div className="relative min-w-0">
			{rowElement}
			<ManagedFoldToggle
				fold={managedFold}
				count={row.managed.count}
				title={row.title}
				linesAbove={linesAbove}
			/>
		</div>
	);
}

/** Where a list row's line starts, in rem: below the row's 6px padding,
 * each line 16px tall with 2px between. The lines above the managed one keep
 * to one line each (the path, title and meta truncate), so its place is
 * fixed. */
function listLineTopRem(linesAbove: number): number {
	return 0.375 + linesAbove * 1.125;
}

/** What a managing row's chevron is called: what pressing it does to the
 * agents it manages, and how many they are, the count its line shows. */
const MANAGED_FOLD_LABEL = {
	closed: {
		one: "agents.row.showManaged.one",
		other: "agents.row.showManaged.other",
	},
	open: {
		one: "agents.row.hideManaged.one",
		other: "agents.row.hideManaged.other",
	},
} as const;

/** A managing row's chevron, beside the row (a button cannot hold buttons)
 * in its leading column, on the line that says what it manages: the dot's
 * column, as a fold's chevron stands on the rows' dot column. It is 24px
 * tall around that line and as wide as the column and its gap. Right opens
 * it and Left closes it. */
function ManagedFoldToggle({
	fold,
	count,
	title,
	linesAbove,
}: {
	fold: AgentRowManagedFold;
	/** How many agents the row manages, at any depth. */
	count: number;
	/** The row's title, which the chevron's name says. */
	title: string;
	linesAbove: number;
}) {
	const words = MANAGED_FOLD_LABEL[fold.open ? "open" : "closed"];
	const onKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
		const open =
			event.key === "ArrowRight"
				? true
				: event.key === "ArrowLeft"
					? false
					: undefined;
		if (open === undefined) return;
		event.preventDefault();
		if (open !== fold.open) fold.onOpenChange(open);
	};
	return (
		<button
			type="button"
			data-slot="agent-row-managed-toggle"
			aria-expanded={fold.open}
			aria-label={t(count === 1 ? words.one : words.other, {
				n: count,
				name: title,
			})}
			className="group/managed-toggle absolute start-0 flex h-6 w-[1.4375rem] items-center justify-center rounded-md outline-none focus-visible:inset-ring-1 focus-visible:inset-ring-ring"
			// 4px above the line, so the 24px box centers on it.
			style={{ top: `${listLineTopRem(linesAbove) - 0.25}rem` }}
			onClick={() => fold.onOpenChange(!fold.open)}
			onKeyDown={onKeyDown}
		>
			<DisclosureChevron
				open={fold.open}
				className="group-hover/managed-toggle:text-foreground group-focus-visible/managed-toggle:text-foreground"
			/>
		</button>
	);
}

/** The title line's text, or the control that stands for it (`name`), which
 * truncates itself so its own edges are not clipped. */
function titleClass(name: ReactNode): string {
	return cn("min-w-0 flex-1 text-foreground", name === undefined && "truncate");
}

/** A row's root element: a button when selecting it does something. A row
 * nobody selects is a plain box: a press on it does nothing, so it is no tab
 * stop and shows no hover, and it can hold a control of its own (`name`). */
function AgentRowRoot({
	onPress,
	className,
	children,
	...attributes
}: {
	onPress: ((event: MouseEvent<HTMLButtonElement>) => void) | undefined;
	className: string;
	children: ReactNode;
	"aria-current"?: "true";
} & { [data: `data-${string}`]: string | undefined }) {
	return onPress ? (
		<button
			type="button"
			data-slot="agent-row"
			className={className}
			onClick={onPress}
			{...attributes}
		>
			{children}
		</button>
	) : (
		<div data-slot="agent-row" className={className} {...attributes}>
			{children}
		</div>
	);
}

/** A card's frame around its row. A button cannot hold buttons, so the
 * card's controls sit beside it in the frame's top-trailing corner. They are
 * level with the first line, which keeps clear of them (holdCardClearance).
 * The lines below run the card's full width. */
function AgentCardFrame({
	actions,
	children,
}: {
	actions?: ReactNode;
	children: ReactNode;
}) {
	return (
		<div className="relative min-w-0 rounded-lg bg-glass-tint inset-ring-1 inset-ring-glass-hairline has-[>button:hover]:bg-glass-tint-hover">
			{children}
			{actions !== undefined && (
				<div
					ref={holdCardClearance}
					data-slot="agent-card-actions"
					className="absolute end-2 top-2.5 flex items-center gap-0.5"
				>
					{actions}
				</div>
			)}
		</div>
	);
}

/** How far the card's first line ends before its padding. It is unset, so
 * zero, on a card without controls. */
const CARD_CLEARANCE = "--agent-card-clearance";

/** The card's lines, first of all. Tailwind reads classes as written, so this
 * names CARD_CLEARANCE literally. */
const CARD_FIRST_LINE_CLEARANCE =
	"[&>:first-child]:pe-[var(--agent-card-clearance,0px)]";

/** Keeps the card's first line clear of the controls: their width plus 4px.
 * The frame insets them 8px where the row insets its text 12px, and 8px
 * separates the two. It writes straight to the frame, before the card first
 * paints and again from every resize observation, which also lands before
 * paint, so the line never trails a change in the controls by a frame. */
function holdCardClearance(controls: HTMLDivElement | null) {
	const frame = controls?.parentElement;
	if (!controls || !frame) return;
	const hold = () =>
		frame.style.setProperty(
			CARD_CLEARANCE,
			`calc(${controls.getBoundingClientRect().width}px + 0.25rem)`,
		);
	hold();
	const observer = new ResizeObserver(hold);
	observer.observe(controls);
	return () => {
		observer.disconnect();
		frame.style.removeProperty(CARD_CLEARANCE);
	};
}
