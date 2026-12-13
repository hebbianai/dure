import type { parsePendingQuestions } from "@/lib/agents/chat/agentPendingPresentation";
import { messageLang, t } from "@/lib/i18n";
import { cn } from "@/lib/utils";

type PendingQuestion = NonNullable<ReturnType<typeof parsePendingQuestions>>[number];

/** A question's header and its text, as every question card heads it. */
export function PendingQuestionHeading({ question }: { question: PendingQuestion }) {
	return (
		<>
			{question.header && (
				<span className="mb-0.5 block text-[10px] tracking-wide text-muted-foreground uppercase">
					{question.header}
				</span>
			)}
			<span lang={messageLang(question.question)} className="block whitespace-pre-wrap">
				{question.question}
			</span>
		</>
	);
}

/** Where an option stands: a dot for one of them, a box where any number may
 * be picked, the shapes of the answers a question form takes. */
function OptionMark({ multiSelect }: { multiSelect: boolean }) {
	return (
		<span
			aria-hidden
			className={cn(
				"mt-[3px] size-2.5 shrink-0 border border-muted-foreground/60",
				multiSelect ? "rounded-[2px]" : "rounded-full",
			)}
		/>
	);
}

/** Questions answered elsewhere, such as in the agent's terminal: what each
 * asks and every answer it offers, without a way to give one here. As tall as
 * a plan the card shows, so the conversation stays in view; the keyboard can
 * reach and scroll the rest, though nothing in it takes an answer. */
export function PendingQuestionSummary({
	questions,
	labelledBy,
}: {
	questions: readonly PendingQuestion[];
	/** The element that names them, such as the card's heading. */
	labelledBy: string;
}) {
	return (
		<div
			role="group"
			aria-labelledby={labelledBy}
			// biome-ignore lint/a11y/noNoninteractiveTabindex: a scrolling region the keyboard must reach
			tabIndex={0}
			className="mt-3 max-h-96 space-y-4 overflow-y-auto rounded-md outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
		>
			{questions.map((question) => (
				<section key={question.id} className="space-y-2">
					<h4 className="text-[13px] leading-5 font-medium text-foreground">
						<PendingQuestionHeading question={question} />
					</h4>
					{question.multiSelect && (
						<p className="text-[11px] leading-4 text-muted-foreground">
							{t("agents.chat.questionSelectAny")}
						</p>
					)}
					<ul className="space-y-1.5">
						{question.options.map((option) => (
							<li key={option.label} className="flex items-start gap-2.5">
								<OptionMark multiSelect={question.multiSelect} />
								<span className="min-w-0">
									<span
										lang={messageLang(option.label)}
										className="block text-xs font-medium text-foreground"
									>
										{option.label}
									</span>
									{option.description && (
										<span
											lang={messageLang(option.description)}
											className="mt-0.5 block whitespace-pre-wrap text-[11px] leading-4 text-muted-foreground"
										>
											{option.description}
										</span>
									)}
								</span>
							</li>
						))}
						{question.allowOther && question.options.length > 0 && (
							<li className="flex items-start gap-2.5 text-xs text-muted-foreground">
								<OptionMark multiSelect={question.multiSelect} />
								{t("agents.chat.questionOtherOption")}
							</li>
						)}
					</ul>
				</section>
			))}
		</div>
	);
}
