import { useId, useState } from "react";
import { ActivityDot } from "@/components/agents/StatusBits";
import { ExternalTextLink } from "@/components/common/ExternalTextLink";
import { FilePath } from "@/components/common/FilePath";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { Textarea } from "@/components/ui/textarea";
import { answerWaitingReview } from "@/lib/agents/waitingReviews";
import { currentLang, t, tAround } from "@/lib/i18n";
import type { WaitingReview } from "@/lib/ipc/dureProjects";
import { errorMessage } from "@/lib/payloadGuards";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { CHAT_GLASS_SURFACE } from "@/lib/ui/chatGlassSurface";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import { cn } from "@/lib/utils";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

function focusReason(field: HTMLTextAreaElement | null) {
	field?.focus();
}

function WriteToReader({ reader, readerId }: WaitingReview) {
	const select = useWorkConversationStore((state) => state.select);
	const link = "h-auto max-w-full whitespace-normal p-0 align-baseline underline";
	return (
		<p>
			{t("work.review.write").split(/(\{reader\}|\{settings\})/).map((part) => {
				if (part === "{reader}") return (
					<Button key={part} variant="link" size="xs" className={link} onClick={() => select(agentKey("local", readerId))}>
						{reader}
					</Button>
				);
				if (part === "{settings}") return (
					<Button key={part} variant="link" size="xs" className={link} onClick={() => openSettingsPage("agents")}>
						{t("settings.dialog.title")}
					</Button>
				);
				return part;
			})}
		</p>
	);
}

export function WorkWaitingReview({ question, author, stack }: {
	question: WaitingReview;
	author: string;
	stack: readonly string[];
}) {
	const { reader, askedMs, number, url, head, files, canAnswer } = question;
	const today = useLocalDayTick();
	const heading = useId();
	const [writing, setWriting] = useState(false);
	const [reason, setReason] = useState("");
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string>();
	const { held, answers, pressHandlers } = useHeldAnswers(stack, [canAnswer, writing]);
	const tooLong = writing && new TextEncoder().encode(reason).length > 8192;
	const [before, after] = tAround(files?.length ? "work.review.changes" : "work.review.unreadFiles", "pr", { author, reader });
	const send = async () => {
		setBusy(true);
		setError(undefined);
		try {
			await answerWaitingReview(question, writing ? reason : undefined);
		} catch (cause) {
			setError(errorMessage(cause));
		} finally {
			setBusy(false);
		}
	};
	return (
		<section
			{...pressHandlers}
			aria-labelledby={heading}
			className={cn("flex min-w-0 shrink-0 gap-2.5 rounded-xl p-3 text-xs [overflow-wrap:anywhere]", CHAT_GLASS_SURFACE)}
		>
			<span className="flex h-4 shrink-0 items-center"><ActivityDot activity="input" decorative /></span>
			<div className="flex min-w-0 flex-1 flex-col gap-1.5">
				<h3 id={heading} className="font-medium">
					{t("work.review.noAnswer", { reader, time: dayAndClockIn(currentLang(), askedMs, today) })}
				</h3>
				<p>
					{before}<ExternalTextLink href={url}>{t("work.side.team.pr", { number })}</ExternalTextLink>{after}
				</p>
				{files && files.length > 0 && (
					<ul className="space-y-1">
						{files.map((path) => <li key={path}><FilePath path={path} className="text-muted-foreground" /></li>)}
					</ul>
				)}
				{canAnswer ? (
					<>
						<p className="mt-1 font-medium">{t("work.review.merge", { head: head.slice(0, 7) })}</p>
						{writing && (
							<Textarea
								ref={focusReason}
								aria-label={t("workspace.health.field.reason")}
								placeholder={t("workspace.health.field.reason")}
								value={reason}
								disabled={busy}
								onChange={(event) => setReason(event.target.value)}
							/>
						)}
						<ErrorText>{tooLong ? t("work.review.tooLong") : error}</ErrorText>
						<div className="mt-1 flex flex-wrap gap-2">
							<Button
								size="sm"
								aria-disabled={held || undefined}
								disabled={busy || (writing && (!reason.trim() || tooLong))}
								onClick={(event) => { if (answers(event)) void send(); }}
							>
								{writing ? t("agents.chat.send") : t("workspace.paneInfo.value.yes")}
							</Button>
							<Button size="sm" variant="outline" disabled={busy} onClick={() => {
								setWriting(!writing);
								setError(undefined);
							}}>
								{writing ? t("common.back") : t("work.review.notYet")}
							</Button>
						</div>
					</>
				) : <WriteToReader {...question} />}
			</div>
		</section>
	);
}
