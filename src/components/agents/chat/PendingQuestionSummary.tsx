import type { parsePendingQuestions } from "@/lib/agents/chat/agentPendingPresentation";
import { messageLang, t } from "@/lib/i18n";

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

/** An option's number, as the terminal numbers it: the key that picks it
 * there. */
function OptionNumber({ n }: { n: number }) {
	return (
		<span className="w-4 shrink-0 text-right text-xs text-muted-foreground tabular-nums">
			{n}.
		</span>
	);
}

/** Questions answered elsewhere, such as in the agent's terminal: what each
 * asks and every answer it offers, numbered as the terminal numbers them and
 * with nothing that looks like an answer to give here. As tall as a plan the
 * card shows, so the conversation stays in view; the keyboard can reach and
 * scroll the rest. */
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
					<ol className="space-y-1.5">
						{question.options.map((option, index) => (
							<li key={option.label} className="flex items-start gap-1.5">
								<OptionNumber n={index + 1} />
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
							<li className="flex items-start gap-1.5 text-xs text-muted-foreground">
								<OptionNumber n={question.options.length + 1} />
								{t("agents.chat.questionOtherOption")}
							</li>
						)}
					</ol>
				</section>
			))}
		</div>
	);
}
