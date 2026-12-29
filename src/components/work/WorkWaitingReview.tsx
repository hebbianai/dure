import { useEffect, useId, useRef, useState } from "react";
import { ActivityDot } from "@/components/agents/StatusBits";
import { ExternalTextLink } from "@/components/common/ExternalTextLink";
import { FilePath } from "@/components/common/FilePath";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { Textarea } from "@/components/ui/textarea";
import { useWorkReaderKey } from "@/components/work/useWorkConversations";
import { answerWaitingReview } from "@/lib/agents/waitingReviews";
import { currentLang, t, tAround } from "@/lib/i18n";
import type { WaitingReview } from "@/lib/ipc/dureProjects";
import { errorMessage } from "@/lib/payloadGuards";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { CHAT_GLASS_SURFACE } from "@/lib/ui/chatGlassSurface";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import { cn } from "@/lib/utils";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

function WriteToReader({ question, projectId }: { question: WaitingReview; projectId: string }) {
	const { reader, readerId } = question;
	const key = useWorkReaderKey(readerId);
	const link = "inline h-auto max-w-full whitespace-normal border-0 p-0 text-left align-baseline font-[inherit] text-[length:inherit] text-link underline decoration-link/40 underline-offset-2 hover:decoration-link [overflow-wrap:anywhere]";
	const choose = (
		<Button role="link" variant="link" size="xs" className={link} onClick={() => openSettingsPage("agents", { readerProject: projectId })}>
			{t(key ? "work.review.choose" : "work.review.chooseAlone", { settings: t("settings.dialog.title") })}
		</Button>
	);
	if (!key) return <p>{choose}</p>;
	const [between, after] = tAround("work.review.alternative", "choose");
	return (
		<p>
			<Button role="link" variant="link" size="xs" className={link}
				onClick={() => useWorkConversationStore.getState().requestComposer(key)}>
				{t("work.review.write", { reader })}
			</Button>
			{between}{choose}{after}
		</p>
	);
}

export function WorkWaitingReview({ question, author, projectId, stack }: {
	question: WaitingReview;
	author: string;
	projectId: string;
	stack: readonly string[];
}) {
	const { reader, askedMs, number, url, head, files, moreFiles, canAnswer } = question;
	const today = useLocalDayTick();
	const heading = useId();
	const field = useRef<HTMLTextAreaElement>(null);
	const submit = useRef<HTMLButtonElement>(null);
	const [moved, setMoved] = useState<{ id: string; base: string }>();
	const [writing, setWriting] = useState(false);
	const [reason, setReason] = useState("");
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string>();
	const { held, answers, pressHandlers } = useHeldAnswers(stack, [canAnswer, writing]);
	const pr = t("work.side.team.pr", { number });
	const commit = head.slice(0, 7);
	useEffect(() => {
		if (writing) field.current?.focus();
	}, [writing]);
	useEffect(() => {
		if (!moved || busy) return;
		// Disabling Send or Yes can drop focus. Leave it alone if the person moved elsewhere.
		if (document.activeElement === document.body || document.activeElement === submit.current)
			(field.current ?? submit.current)?.focus();
	}, [moved, busy]);
	const tooLong = writing && new TextEncoder().encode(reason).length > 8192;
	const [before, after] = tAround(files?.length ? "work.review.changes" : "work.review.unreadFiles", "pr", { author, reader });
	const send = async () => {
		setBusy(true);
		setMoved(undefined);
		setError(undefined);
		try {
			const next = await answerWaitingReview(question, writing ? reason : undefined);
			if (next) setMoved({ id: next.question.id, base: next.base });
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
					{before}<ExternalTextLink href={url}>{pr}</ExternalTextLink>{after}
				</p>
				{files && files.length > 0 && (
					<ul className="space-y-1">
						{files.map((path) => <li key={path}><FilePath path={path} className="text-muted-foreground" /></li>)}
						{moreFiles && <li className="text-muted-foreground">{t("work.review.moreFiles", { count: moreFiles.toLocaleString(currentLang()) })}</li>}
					</ul>
				)}
				{canAnswer ? (
					<>
						{moved?.id === question.id && (
							<p role="status" className="text-status-warn">
								{t("work.review.moved", { pr, reader, head: commit, base: moved.base })}
							</p>
						)}
						<p className="mt-1 font-medium">{t("work.review.merge", { head: commit })}</p>
						{writing && (
							<Textarea
								ref={field}
								aria-label={t("workspace.health.field.reason")}
								placeholder={t("workspace.health.field.reason")}
								value={reason}
								readOnly={busy}
								onChange={(event) => setReason(event.target.value)}
							/>
						)}
						<ErrorText>{tooLong ? t("work.review.tooLong") : error}</ErrorText>
						<div className="mt-1 flex flex-wrap gap-2">
							<Button
								ref={submit}
								size="sm"
								aria-disabled={held || undefined}
								disabled={busy || (writing && (!reason.trim() || tooLong))}
								onClick={(event) => { if (answers(event)) void send(); }}
							>
								{writing ? t("agents.chat.send") : t("workspace.paneInfo.value.yes")}
							</Button>
							<Button size="sm" variant="outline" disabled={busy} onClick={() => {
								if (writing) setMoved(undefined);
								setWriting(!writing);
								setError(undefined);
							}}>
								{writing ? t("common.back") : t("work.review.notYet")}
							</Button>
						</div>
					</>
				) : (
					<>
						<p className="text-muted-foreground">{t("work.review.signedApp", { reader })}</p>
						<WriteToReader question={question} projectId={projectId} />
					</>
				)}
			</div>
		</section>
	);
}
