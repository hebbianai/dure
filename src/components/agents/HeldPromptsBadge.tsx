import { Popover } from "radix-ui";
import { useEffect, useState } from "react";
import { useNowTick } from "@/components/spaces/useNowTick";
import { Button } from "@/components/ui/button";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { useSenderAgentNames } from "@/components/agents/useSenderAgentNames";
import {
	type HeldDraft,
	heldPromptsOf,
	heldSendersBadge,
	heldSendersLine,
} from "@/lib/agents/heldPrompts";
import { messageLang, t } from "@/lib/i18n";
import type {
	HmuxAgentRuntimeState,
	HmuxHeldPrompts,
} from "@/lib/ipc/hmuxContracts";
import { MENU_SIDE_OFFSET } from "@/lib/ui/menuSurface";
import { formatRelativeAge } from "@/lib/ui/relativeAge";
import {
	type HeldDraftResolution,
	type HeldDraftResolver,
	takeHeldDraftReview,
	useHeldDraftReviewRequested,
	usePaneHeldDraft,
} from "@/lib/workspace/pane/paneHeldDraft";

/** Messages the Host could not hand to this agent because unsent text stands
 * at its prompt, from the Host's own count of distinct messages, and who
 * sent the most of them; the popover names every sender. What the person's
 * Enter opened holds messages too: the popover then says to close it, as
 * there is no text to decide about. Otherwise the badge opens
 * the text itself and the person's two choices about it, Send and Clear,
 * each confirmed in place (#1036). Dure never decides for the person: both
 * are the person's keys, written only on the draft they saw. A row that says
 * the text holds messages opens this pane with the popover open
 * (`requestHeldDraftReview`). */
export function HeldPromptsBadge({
	runtime,
	paneId,
	agentId,
}: {
	runtime: HmuxAgentRuntimeState | undefined;
	/** The pane's runtime id, which its terminal surface publishes the text
	 * under. */
	paneId?: string;
	agentId?: string;
}) {
	const held = heldPromptsOf(runtime);
	const now = useNowTick(held !== undefined);
	const { draft, resolve } = usePaneHeldDraft(paneId);
	const [open, setOpen] = useState(false);
	const [trigger, setTrigger] = useState<HTMLButtonElement | null>(null);
	const reviewRequested = useHeldDraftReviewRequested(agentId);
	const agentName = useSenderAgentNames(held?.senders);
	useEffect(() => {
		if (held && reviewRequested && takeHeldDraftReview(agentId)) setOpen(true);
	}, [held, reviewRequested, agentId]);
	if (!held) return null;
	const status =
		held.count === 1
			? t("agents.heldPrompts.status.one")
			: t("agents.heldPrompts.status.other", { n: held.count });
	const senders = heldSendersBadge(held, agentName);
	return (
		<Popover.Root open={open} onOpenChange={setOpen}>
			<Popover.Trigger asChild>
				<button
					ref={setTrigger}
					type="button"
					data-slot="held-prompts-badge"
					className="inline-flex shrink-0 items-baseline gap-1 rounded-sm text-meta leading-none text-status-warn outline-none focus-visible:ring-1 focus-visible:ring-ring"
				>
					<span>{status}</span>
					{senders ? (
						<span
							data-slot="held-prompts-senders"
							className="max-w-32 truncate"
						>
							{senders}
						</span>
					) : null}
				</button>
			</Popover.Trigger>
			<Popover.Portal container={trigger?.ownerDocument.body}>
				<Popover.Content
					data-slot="held-prompts-popover"
					aria-label={status}
					side="bottom"
					align="start"
					sideOffset={MENU_SIDE_OFFSET}
					collisionPadding={8}
					// A decision about the person's own text reads on an opaque
					// surface, never glass over a pane's output (SOUL §4).
					className="z-50 flex w-80 max-w-[calc(100vw-16px)] origin-(--radix-popover-content-transform-origin) flex-col gap-2 rounded-lg bg-popover p-3 text-popover-foreground shadow-menu inset-ring-1 inset-ring-border outline-none duration-150 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 motion-reduce:animate-none motion-reduce:transform-none motion-reduce:duration-0"
				>
					<HeldSummary
						held={held}
						age={formatRelativeAge(held.sinceUnixMs, now)}
						from={heldSendersLine(held, agentName)}
					/>
					{held.openedByEnter ? null : (
						<HeldDraftDecision
							draft={draft}
							resolve={resolve}
							onWritten={() => setOpen(false)}
						/>
					)}
				</Popover.Content>
			</Popover.Portal>
		</Popover.Root>
	);
}

/** What holds the messages, who sent them, and what lets the agent read
 * them. */
function HeldSummary({
	held,
	age,
	from,
}: {
	held: HmuxHeldPrompts;
	age: string;
	/** Who sent the held messages, when the Host named them. */
	from: string | undefined;
}) {
	const { count, openedByEnter } = held;
	const [one, other, description] = openedByEnter
		? ([
				"agents.heldPrompts.opened.one",
				"agents.heldPrompts.opened.other",
				"agents.heldPrompts.opened.description",
			] as const)
		: ([
				"agents.row.heldPrompts.one",
				"agents.row.heldPrompts.other",
				"agents.heldPrompts.description",
			] as const);
	return (
		<div className="flex flex-col gap-0.5">
			<p className="text-[13px] leading-[18px] font-medium">
				{count === 1 ? t(one) : t(other, { n: count })}
			</p>
			{from ? (
				<p
					data-slot="held-prompts-from"
					className="text-meta text-muted-foreground"
				>
					{from}
				</p>
			) : null}
			<p className="text-meta text-muted-foreground">
				{t(description, { age })}
			</p>
		</div>
	);
}

type Problem = "changed" | "unavailable";

const PROBLEM_TEXT: Record<Problem, string> = {
	changed: "agents.heldPrompts.changed",
	unavailable: "agents.heldPrompts.unavailable",
};

function HeldDraftDecision({
	draft,
	resolve,
	onWritten,
}: {
	draft: HeldDraft | undefined;
	resolve: HeldDraftResolver | undefined;
	onWritten: () => void;
}) {
	const [confirming, setConfirming] = useState<HeldDraftResolution>();
	const [busy, setBusy] = useState(false);
	const [problem, setProblem] = useState<Problem>();
	// A confirmation is for the text on screen: a new draft asks again.
	const revision = draft?.revision;
	useEffect(() => {
		setConfirming(undefined);
		if (revision !== undefined) setProblem(undefined);
	}, [revision]);
	const decide = async (resolution: HeldDraftResolution) => {
		if (!draft || !resolve) return;
		setBusy(true);
		setProblem(undefined);
		const outcome = await resolve(draft.revision, resolution);
		setBusy(false);
		setConfirming(undefined);
		if (outcome === "written") onWritten();
		else setProblem(outcome);
	};
	return (
		<>
			{draft ? (
				<blockquote
					data-slot="held-draft-preview"
					lang={messageLang(draft.preview)}
					aria-label={t("agents.heldPrompts.draftLabel")}
					className="max-h-28 overflow-y-auto rounded-md bg-muted px-2.5 py-2 text-[13px] leading-[18px] whitespace-pre-wrap break-words text-foreground"
				>
					{draft.preview}
				</blockquote>
			) : (
				<p className="text-meta text-muted-foreground">
					{t("agents.heldPrompts.unreadable")}
				</p>
			)}
			{problem && (
				<p role="status" className="text-meta text-destructive">
					{t(PROBLEM_TEXT[problem])}
				</p>
			)}
			{draft && !resolve && (
				<p className="text-meta text-muted-foreground">
					{t("agents.heldPrompts.readOnly")}
				</p>
			)}
			{draft &&
				resolve &&
				(confirming ? (
					<InlineConfirmRow
						question={
							confirming === "submit"
								? t("agents.heldPrompts.confirmSend")
								: t("agents.heldPrompts.confirmClear")
						}
						confirmLabel={
							confirming === "submit"
								? t("agents.heldPrompts.confirmSendAction")
								: t("agents.heldPrompts.confirmClearAction")
						}
						confirmVariant={confirming === "submit" ? "default" : "destructive"}
						busy={busy}
						onConfirm={() => void decide(confirming)}
						onCancel={() => setConfirming(undefined)}
						className="px-2"
					/>
				) : (
					<div className="flex justify-end gap-1.5">
						<Button
							type="button"
							size="xs"
							variant="ghost"
							onClick={() => setConfirming("clear")}
						>
							{t("agents.heldPrompts.clear")}
						</Button>
						<Button
							type="button"
							size="xs"
							variant="secondary"
							onClick={() => setConfirming("submit")}
						>
							{t("agents.heldPrompts.send")}
						</Button>
					</div>
				))}
		</>
	);
}
