import {
	type MouseEvent,
	type ReactElement,
	type ReactNode,
	useId,
	useMemo,
	useRef,
	useState,
} from "react";
import { ChatMarkdown } from "@/components/agents/chat/ChatMarkdown";
import { PermissionFiles } from "@/components/agents/chat/PermissionFiles";
import { useStackedAnswers } from "@/components/agents/chat/useStackedAnswers";
import {
	PendingQuestionHeading,
	PendingQuestionSummary,
} from "@/components/agents/chat/PendingQuestionSummary";
import { ActivityDot } from "@/components/agents/StatusBits";
import { CodeBlock } from "@/components/common/CodeBlock";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { AgentPendingRequestV1 } from "@/lib/agents/chat/agentConversationContract";
import {
	buildPendingQuestionAnswers,
	PENDING_REQUEST_DISPLAY_STATE,
	type PendingReconnectPresentation,
	parsePendingPermissionPresentation,
	parsePendingPlanApproval,
	parsePendingQuestions,
	parsePendingReconnect,
	pendingRequestHeading,
	permissionSaysMore,
	questionSaysMore,
} from "@/lib/agents/chat/agentPendingPresentation";
import { opaqueJsonText } from "@/lib/agents/chat/chatFormat";
import { Disclosure } from "@/components/ui/disclosure";
import { messageLang, t } from "@/lib/i18n";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { CHAT_GLASS_SURFACE } from "@/lib/ui/chatGlassSurface";
import { cn } from "@/lib/utils";
import { useUnsentText } from "@/lib/ui/unsentText";

/** What the person chose and wrote for a card's questions, by their place. */
interface PendingQuestionDraft {
	readonly selections: Readonly<Record<number, ReadonlySet<number>>>;
	readonly otherAnswers: Readonly<Record<number, string>>;
	pick(question: number, option: number, multiSelect: boolean): void;
	write(question: number, words: string, multiSelect: boolean): void;
}

/** The card's own draft: own words stand in place of the choices. */
function useOwnQuestionDraft(): PendingQuestionDraft {
	const [selections, setSelections] = useState<Record<number, Set<number>>>({});
	const [otherAnswers, setOtherAnswers] = useState<Record<number, string>>({});
	return {
		selections,
		otherAnswers,
		pick: (questionIndex, optionIndex, multiSelect) => {
			setSelections((current) => {
				const next = new Set(current[questionIndex]);
				if (multiSelect && next.has(optionIndex)) next.delete(optionIndex);
				else {
					if (!multiSelect) next.clear();
					next.add(optionIndex);
				}
				return { ...current, [questionIndex]: next };
			});
			setOtherAnswers((current) => {
				if (!current[questionIndex]) return current;
				const next = { ...current };
				delete next[questionIndex];
				return next;
			});
		},
		write: (questionIndex, words) => {
			setOtherAnswers((current) => ({ ...current, [questionIndex]: words }));
			if (words) {
				setSelections((current) => ({
					...current,
					[questionIndex]: new Set(),
				}));
			}
		},
	};
}

function PendingQuestionForm({
	questions,
	requestId,
	busy,
	settled,
	draft,
	held,
	declinable,
	onAnswer,
	onOptionClick,
}: {
	questions: ReturnType<typeof parsePendingQuestions>;
	requestId: string;
	busy: boolean;
	/** The answers are given: they show, and nothing changes or sends them. */
	settled: boolean;
	/** Where the surface keeps the answers, when not in this card. */
	draft?: PendingQuestionDraft;
	/** Nothing is answered yet; the person can already choose and type. */
	held: boolean;
	/** The question can be declined from here. */
	declinable: boolean;
	onAnswer(value: unknown, click?: { readonly detail: number }): void;
	/** Stops a click that must not choose an option. */
	onOptionClick(click: MouseEvent): void;
}) {
	const formId = useId();
	const own = useOwnQuestionDraft();
	const { selections, otherAnswers, pick, write } = draft ?? own;
	useUnsentText(
		!settled &&
			Object.values(otherAnswers).some((answer) => answer.trim() !== ""),
	);
	const decline = declinable && (
		<Button
			type="button"
			size="sm"
			variant="outline"
			disabled={busy}
			{...heldButton(held)}
			onClick={(click) => onAnswer({ decision: "deny" }, click)}
		>
			{t("agents.chat.declineQuestion")}
		</Button>
	);
	if (!questions) {
		return decline ? (
			<div className="mt-3 flex justify-end">{decline}</div>
		) : null;
	}
	if (questions.some((question) => question.isSecret)) {
		return (
			<div className="mt-3 space-y-3">
				<p className="text-[11px] leading-4 text-muted-foreground">
					{t("agents.chat.sensitiveAnswerUnsupported")}
				</p>
				{decline && <div className="flex justify-end">{decline}</div>}
			</div>
		);
	}

	const answers = buildPendingQuestionAnswers(
		questions,
		selections,
		otherAnswers,
	);
	// Once one of several is answered, each other says that it keeps Send shut.
	const answered = questions.map(
		(question, index) =>
			buildPendingQuestionAnswers(
				[question],
				{ 0: selections[index] ?? new Set<number>() },
				{ 0: otherAnswers[index] ?? "" },
			) !== undefined,
	);
	const marksOpen = !busy && !settled && answered.includes(true);
	return (
		<form
			className="mt-3 space-y-4"
			onSubmit={(event) => {
				event.preventDefault();
				if (!answers || busy || settled) return;
				onAnswer({ answers });
			}}
		>
			{questions.map((question, questionIndex) => {
				const selected = selections[questionIndex] ?? new Set<number>();
				return (
					<fieldset key={question.id} className="space-y-2">
						<legend className="text-[13px] leading-5 font-medium text-foreground">
							<PendingQuestionHeading question={question} />
							{marksOpen &&
								// A question that is only written says so at its field.
								question.options.length > 0 &&
								!answered[questionIndex] && (
								<span className="block text-[11px] font-normal text-muted-foreground">
									{question.allowOther
										? t("agents.chat.questionOpenOrWrite")
										: t("agents.chat.questionOpen")}
								</span>
							)}
						</legend>
						{/* A pointer's press begun during the hold was not meant for them. */}
						{question.options.length > 0 && (
							<div
								className={cn("space-y-1.5", held && "pointer-events-none")}
								onClickCapture={onOptionClick}
							>
								{question.options.map((option, optionIndex) => {
									const isSelected = selected.has(optionIndex);
									const labelId = `${formId}-q${questionIndex}-o${optionIndex}-label`;
									const descriptionId = `${formId}-q${questionIndex}-o${optionIndex}-description`;
									return (
										<label
											key={`${optionIndex}:${option.label}`}
											className={cn(
												"flex cursor-pointer items-start gap-2.5 rounded-lg border px-2.5 py-2 text-left transition-colors",
												isSelected
													? "border-foreground/30 bg-glass-tint-selected"
													: "border-glass-hairline hover:bg-glass-tint-hover",
												(busy || (settled && !isSelected)) &&
													"cursor-not-allowed opacity-50",
												settled && "pointer-events-none",
											)}
										>
											<input
												type={question.multiSelect ? "checkbox" : "radio"}
												name={`${requestId}:question:${questionIndex}`}
												checked={isSelected}
												disabled={busy || settled}
												aria-labelledby={labelId}
												aria-describedby={
													option.description ? descriptionId : undefined
												}
												className="mt-0.5 size-3.5 shrink-0 accent-foreground"
												onChange={() =>
													pick(
														questionIndex,
														optionIndex,
														question.multiSelect,
													)
												}
											/>
											<span className="min-w-0">
												<span
													id={labelId}
													lang={messageLang(option.label)}
													className="block text-xs font-medium text-foreground"
												>
													{option.label}
												</span>
												{option.description && (
													<span
														id={descriptionId}
														lang={messageLang(option.description)}
														className="mt-0.5 block text-[11px] leading-4 text-muted-foreground"
													>
														{option.description}
													</span>
												)}
											</span>
										</label>
									);
								})}
							</div>
						)}
						{question.allowOther &&
							!(settled && !otherAnswers[questionIndex]) && (
							<label className="block space-y-1.5">
								<span className="text-[11px] text-muted-foreground">
									{question.options.length > 0
										? t("agents.chat.otherAnswer")
										: t("agents.chat.answerPlaceholder")}
								</span>
								<Input
									value={otherAnswers[questionIndex] ?? ""}
									placeholder={t("agents.chat.answerPlaceholder")}
									disabled={busy}
									readOnly={settled}
									onChange={(event) =>
										write(
											questionIndex,
											event.target.value,
											question.multiSelect,
										)
									}
								/>
							</label>
						)}
					</fieldset>
				);
			})}
			{!settled && (
				<div className="flex flex-wrap justify-end gap-2">
					{decline}
					<Button
						type="submit"
						size="sm"
						disabled={busy || !answers}
						{...heldButton(held)}
					>
						{t("agents.chat.submitAnswer")}
					</Button>
				</div>
			)}
		</form>
	);
}

/** A request's answers, at the card's end. An `aside` is read on
 * the way to them: beside them where it fits on their line and above them
 * where it does not, with the answers kept together: on one row, or, where
 * they do not fit on one, in one full-width column with the last of them,
 * the main answer, on top. */
function PermissionAnswers({
	aside,
	saves,
	children,
}: {
	aside?: string;
	/** What "Always allow" saves, said with the answers. */
	saves?: ReactNode;
	/** The answers, least committal first, each with a key and its words. */
	children: readonly ReactElement<{ children: string }>[];
}) {
	const row = useRef<HTMLDivElement>(null);
	const say = JSON.stringify(
		children.map((answer) => [answer.key, answer.props.children]),
	);
	const stacked = useStackedAnswers(row, say);
	const answers = stacked
		? "flex w-full flex-col gap-2 [&>*]:w-full"
		: "flex flex-wrap justify-end gap-2";
	const shown = stacked ? [...children].reverse() : children;
	const lines = [aside, saves].filter(Boolean);
	if (lines.length === 0)
		return (
			<div ref={row} className={cn("mt-3", answers)}>
				{shown}
			</div>
		);
	const line = "text-balance text-[11px] leading-4 text-muted-foreground";
	return (
		<div className="mt-3 flex flex-wrap items-center justify-end gap-x-3 gap-y-2">
			{lines.length === 1 ? (
				<p className={cn("min-w-0 flex-auto", line)}>{lines[0]}</p>
			) : (
				<div className="min-w-0 flex-auto space-y-1">
					<p className={line}>{aside}</p>
					<p className={line}>{saves}</p>
				</div>
			)}
			<div ref={row} className={answers}>
				{shown}
			</div>
		</div>
	);
}

/** An answer's button while its card is held: off, but it keeps the focus. */
function heldButton(held: boolean) {
	return {
		"aria-disabled": held || undefined,
		className: held ? "opacity-50" : undefined,
	};
}

/** The answers to a connector that needs reconnecting. Opening its page
 * answers nothing: the provider tries the tool again at the answer, so that
 * waits until the person says they are done. */
function ReconnectAnswers({
	reconnect,
	busy,
	held,
	onPress,
	onAnswer,
}: {
	reconnect: PendingReconnectPresentation;
	busy: boolean;
	held: boolean;
	/** Whether a click on the card is meant for it. */
	onPress(click: MouseEvent): boolean;
	onAnswer(value: unknown, click: MouseEvent): void;
}) {
	const [opened, setOpened] = useState(false);
	const button = { size: "sm", disabled: busy, ...heldButton(held) } as const;
	return (
		<PermissionAnswers
			aside={t("agents.chat.reconnect.opens", { host: reconnect.host })}
		>
			{[
				<Button
					key="decline"
					{...button}
					variant="outline"
					onClick={(click) => onAnswer({ decision: "deny" }, click)}
				>
					{t("agents.chat.reconnect.decline")}
				</Button>,
				<Button
					key="done"
					{...button}
					variant={opened ? "default" : "outline"}
					onClick={(click) => onAnswer({ decision: "allow" }, click)}
				>
					{t("agents.chat.reconnect.done")}
				</Button>,
				<Button
					key="open"
					{...button}
					variant={opened ? "outline" : "default"}
					onClick={(click) => {
						if (!onPress(click)) return;
						setOpened(true);
						void openExternalUrl(reconnect.url);
					}}
				>
					{t("agents.chat.reconnect.open")}
				</Button>,
			]}
		</PermissionAnswers>
	);
}

/** A permission answer a card can offer. */
type PendingPermissionDecision = "allow" | "allow_always" | "deny";

const DEFAULT_PERMISSION_DECISIONS: readonly PendingPermissionDecision[] = [
	"allow",
	"deny",
];

interface AgentPendingRequestCardProps {
	pending: AgentPendingRequestV1;
	busy: boolean;
	onAnswer(answer: unknown): void;
	/** The answers a permission request offers; Allow and Deny by default. With
	 * none, `notice` says where the request is answered instead. */
	permissionDecisions?: readonly PendingPermissionDecision[];
	/** The request is answered elsewhere, such as in the agent's terminal: the
	 * card shows what it asks without its answers, and `notice` says where. */
	answersElsewhere?: boolean;
	/** A question can be declined from the card, as it can by default;
	 * without, it is answered with what it asks alone. */
	questionDeclinable?: boolean;
	/** Where the surface keeps a question's answers until they are sent, such
	 * as for the agent's next card; in the card itself by default. */
	questionDraft?: PendingQuestionDraft;
	/** A question's answers are given: the card shows them, and `notice` says
	 * what became of them. */
	questionSettled?: boolean;
	/** In place of the heading that asks for an answer, once none is asked for
	 * any more: quiet, and without the mark. */
	settledHeading?: string;
	/** Shown above the answers, such as why the last answer did not land. */
	notice?: ReactNode;
	/** One quiet line beside a permission request's answers, such as what the
	 * card does not show. */
	aside?: string;
	/** What "Always allow" saves, shown with it: the rule as the provider
	 * writes it. */
	alwaysRule?: string;
	/** The requests whose cards are drawn together with this one, itself
	 * included: when they change, the cards may have moved. */
	stack?: readonly string[];
}

/** A pending request and its answers. Each request has a card of its own, so
 * a press answers the request it began on. */
export function AgentPendingRequestCard(props: AgentPendingRequestCardProps) {
	const { interactionSessionId, runtime, request } = props.pending;
	return (
		<RequestCard
			key={JSON.stringify([
				interactionSessionId,
				runtime.runtimeGeneration,
				request.requestId,
			])}
			{...props}
		/>
	);
}

function RequestCard({
	pending,
	busy,
	onAnswer: give,
	permissionDecisions = DEFAULT_PERMISSION_DECISIONS,
	answersElsewhere = false,
	questionDeclinable = true,
	questionDraft,
	questionSettled = false,
	settledHeading,
	notice,
	aside,
	alwaysRule,
	stack,
}: AgentPendingRequestCardProps) {
	const permission = useMemo(
		() => parsePendingPermissionPresentation(pending.request.payload),
		[pending.request.payload],
	);
	// The reason stands above the answers: when it changes, they move.
	const { held, answers, pressHandlers, pressBeganHeld } = useHeldAnswers(
		stack,
		[
			permissionDecisions,
			alwaysRule ?? null,
			permission?.decisionReason ?? null,
		],
	);
	const onPress = (click?: { readonly detail: number }) =>
		answers(click) && !busy;
	const onAnswer = (answer: unknown, click?: { readonly detail: number }) => {
		if (onPress(click)) give(answer);
	};
	const headingId = useId();
	const [detailsExpanded, setDetailsExpanded] = useState(false);
	const questions = useMemo(
		() =>
			pending.request.kind === "question"
				? parsePendingQuestions(pending.request.payload)
				: undefined,
		[pending.request.kind, pending.request.payload],
	);
	const reconnect = useMemo(
		() =>
			pending.request.kind === "question"
				? parsePendingReconnect(pending.request.payload)
				: undefined,
		[pending.request.kind, pending.request.payload],
	);
	const planApproval = useMemo(
		() =>
			pending.request.kind === "permission"
				? parsePendingPlanApproval(pending.request.payload)
				: undefined,
		[pending.request.kind, pending.request.payload],
	);
	// "Always allow" only beside the rule it saves.
	const offersAlways =
		!planApproval &&
		Boolean(alwaysRule) &&
		permissionDecisions.includes("allow_always");
	// Only what the card does not say already.
	const hasDetails = useMemo(
		() =>
			pending.request.kind === "question"
				? questionSaysMore(pending.request.payload)
				: planApproval !== undefined ||
					permissionSaysMore(pending.request.payload, permission.title, [
						permission.description,
						permission.blockedPath,
						permission.decisionReason,
					]),
		[pending.request.kind, pending.request.payload, permission, planApproval],
	);
	return (
		<section
			{...pressHandlers}
			aria-labelledby={
				pending.request.kind === "permission" || questions || reconnect
					? headingId
					: undefined
			}
			className={cn(
				"min-w-0 [overflow-wrap:anywhere] rounded-xl px-3 py-3 text-xs",
				CHAT_GLASS_SURFACE,
			)}
		>
			<div className="flex gap-2.5">
				{/* The heading names the request, so the mark is decorative;
				    its box is the heading's first line, which centres it there. */}
				{!settledHeading && (
					<span className="flex h-4 shrink-0 items-center">
						<ActivityDot
							activity={PENDING_REQUEST_DISPLAY_STATE[pending.request.kind]}
							decorative
						/>
					</span>
				)}
				<div className="min-w-0">
					<h3
						id={headingId}
						className={cn(
							"font-medium",
							settledHeading ? "text-muted-foreground" : "text-foreground",
						)}
					>
						{settledHeading ? (
							<span role="status">{settledHeading}</span>
						) : (
							pendingRequestHeading(pending.request)
						)}
						{pending.request.kind === "question" && questions?.[0] && (
							<span className="sr-only">: {questions[0].question}</span>
						)}
					</h3>
					{planApproval && (
						<p className="mt-1 leading-4 text-muted-foreground">
							{t("agents.chat.planApprovalDescription")}
						</p>
					)}
					{reconnect?.message && (
						<p
							lang={messageLang(reconnect.message)}
							className="mt-1 leading-4 text-muted-foreground"
						>
							{reconnect.message}
						</p>
					)}
					{!planApproval &&
						pending.request.kind === "permission" &&
						permission.description && (
							<p
								lang={messageLang(permission.description)}
								// A command's lines and blanks are part of what it does.
								className="mt-1 whitespace-pre-wrap leading-4 text-muted-foreground"
							>
								{permission.description}
							</p>
						)}
					{pending.request.kind === "permission" && permission.files && (
						<PermissionFiles files={permission.files} />
					)}
					{pending.request.kind === "permission" && permission.blockedPath && (
						<code className="mt-1.5 block truncate font-mono text-[11px] text-muted-foreground">
							{permission.blockedPath}
						</code>
					)}
					{pending.request.kind === "permission" &&
						permission.decisionReason && (
							<p className="mt-1 text-[11px] leading-4 text-muted-foreground">
								{permission.decisionReason}
							</p>
						)}
				</div>
			</div>

			{planApproval?.plan && (
				<div
					data-selectable
					className="mt-3 max-h-96 overflow-y-auto rounded-lg border border-glass-hairline px-3 py-2 text-[13px]"
				>
					<ChatMarkdown markdown={planApproval.plan} />
				</div>
			)}
			{planApproval?.planFilePath && (
				<code className="mt-1.5 block truncate font-mono text-[11px] text-muted-foreground">
					{planApproval.planFilePath}
				</code>
			)}

			{pending.request.kind === "question" && answersElsewhere && questions && (
				<PendingQuestionSummary questions={questions} labelledBy={headingId} />
			)}
			{pending.request.kind === "question" && !answersElsewhere && !reconnect && (
				<PendingQuestionForm
					questions={questions}
					requestId={pending.request.requestId}
					busy={busy}
					settled={questionSettled}
					draft={questionDraft}
					held={held}
					declinable={questionDeclinable}
					onAnswer={onAnswer}
					onOptionClick={(click) => {
						if (click.detail === 0 || !pressBeganHeld()) return;
						click.preventDefault();
						click.stopPropagation();
					}}
				/>
			)}

			{hasDetails && (
				<Disclosure
					className="mt-3"
					label={t("agents.chat.requestDetails")}
					bodyClassName="mt-2"
					onOpenChange={setDetailsExpanded}
				>
					{detailsExpanded && (
						<CodeBlock maxHeightClass="max-h-56">
							{opaqueJsonText(pending.request.payload)}
						</CodeBlock>
					)}
				</Disclosure>
			)}

			{notice && <div className="mt-3">{notice}</div>}

			{reconnect && !answersElsewhere && (
				<ReconnectAnswers
					reconnect={reconnect}
					busy={busy}
					held={held}
					onPress={onPress}
					onAnswer={onAnswer}
				/>
			)}

			{pending.request.kind === "permission" &&
				!answersElsewhere &&
				permissionDecisions.length > 0 && (
					<PermissionAnswers
						aside={aside}
						saves={
							offersAlways && (
								<>
									{t("agents.chat.allowAlwaysSaves")}{" "}
									<code
										data-selectable
										className="font-mono text-foreground [overflow-wrap:anywhere]"
									>
										{alwaysRule}
									</code>
								</>
							)
						}
					>
						{[
							permissionDecisions.includes("deny") && (
								<Button
									key="deny"
									size="sm"
									variant="outline"
									disabled={busy}
									{...heldButton(held)}
									onClick={(click) => onAnswer({ decision: "deny" }, click)}
								>
									{planApproval
										? t("agents.chat.planKeepPlanning")
										: t("agents.chat.deny")}
								</Button>
							),
							offersAlways && (
								<Button
									key="allow_always"
									size="sm"
									variant="outline"
									disabled={busy}
									{...heldButton(held)}
									onClick={(click) =>
										onAnswer({ decision: "allow_always" }, click)
									}
								>
									{t("agents.chat.allowAlways")}
								</Button>
							),
							permissionDecisions.includes("allow") && (
								<Button
									key="allow"
									size="sm"
									disabled={busy}
									{...heldButton(held)}
									onClick={(click) => onAnswer({ decision: "allow" }, click)}
								>
									{planApproval
										? t("agents.chat.planApprove")
										: permission.allowScope === "turn"
											? t("agents.chat.allowForTurn")
											: t("agents.chat.allow")}
								</Button>
							),
						].filter((answer) => answer !== false)}
					</PermissionAnswers>
				)}
		</section>
	);
}
