import { useEffect, useState } from "react";
import { ChoiceGroup } from "@/components/team/TeamChoices";
import { TeamMessageContent } from "@/components/team/TeamMessageContent";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { useFlowRequest } from "@/components/team/flows/TeamFlowsContext";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { t } from "@/lib/i18n";
import type { TeamMessage, TeamOutcome } from "@/lib/team/teamModel";
import { type AnswerFindings, answerPlace, type AnswerProject, privateAnswerFindings } from "@/lib/work/cloudPlace";
import { answerWarning, teammateName, teammateQuestion, teammateQuote, visibleTeammateText } from "@/lib/work/teammateText";

/** Check the editable lines only, after a pause in typing, by the rules of the
 * agent's project. An older backend leaves the local hints in place, and a slow
 * one also says so. No check ever sends a reply. */
function useAnswerCheck(draft: string | undefined, project: AnswerProject | undefined) {
	const [checked, setChecked] = useState<AnswerFindings & { draft: string; project?: AnswerProject }>();
	useEffect(() => {
		if (!draft?.trim()) return;
		let current = true;
		let hasRules = project?.kind !== "no_project";
		const finish = (result: AnswerFindings) => {
			if (!current) return;
			current = false;
			clearTimeout(deadline);
			setChecked({ ...result, draft, project });
		};
		const check = async () => {
			const place = await answerPlace(project);
			hasRules = place?.kind !== "no_project";
			if (current) finish(await privateAnswerFindings(draft, place));
		};
		const deadline = setTimeout(() => finish({ findings: [], rulesUnread: hasRules }), 2_000);
		const pause = setTimeout(() => void check(), 150);
		return () => {
			current = false;
			clearTimeout(pause);
			clearTimeout(deadline);
			// Undoing an edit must wait for its own check, too.
			setChecked(undefined);
		};
	}, [draft, project]);
	const result = checked?.draft === draft && checked?.project === project ? checked : undefined;
	return {
		checking: !!draft?.trim() && !result,
		warning: draft && answerWarning(draft, result?.findings, result?.rulesUnread),
	};
}

/** Mounted per question. Only the owner can move words in either direction.
 * A late agent answer leaves a reply that the owner started alone. */
export function WorkTeammateQuestion({
	agentName, project, teammate, question, follows, blocked, asked, answer, combined, posts, onAsk, onSend, onDismiss,
}: {
	agentName: string;
	/** Undefined when the app can't tell which project the agent works in. */
	project: AnswerProject | undefined;
	teammate: string;
	question: string;
	follows?: string;
	blocked?: boolean;
	combined?: boolean;
	posts?: readonly TeamMessage[];
	asked: boolean;
	answer?: string;
	onAsk(exactPreview: string): Promise<TeamOutcome>;
	onSend(exactPreview: string): Promise<TeamOutcome>;
	onDismiss(): void;
}) {
	const { busy, notice, run } = useFlowRequest();
	const [own, setOwn] = useState<string>();
	const [edited, setEdited] = useState<string>();
	const name = teammateName(teammate);
	const agent = teammateName(agentName);
	const prompt = teammateQuestion(teammate, question);
	const [chosen, choose] = useState<TeamMessage>();
	const selected = posts?.find((post) => post.seq === chosen?.seq && post.body === chosen.body);
	const words = selected?.body ?? answer;
	const reviewing = asked && words !== undefined && own === undefined;
	const draft = reviewing ? edited ?? visibleTeammateText(words) : own;
	const source = reviewing ? t("work.teammate.source", { agent }) : undefined;
	const outgoing = source ? `${source}\n${draft}` : draft;
	const { checking, warning } = useAnswerCheck(draft, project);
	const reply = t("work.teammate.reply", { name });
	return (
		<section
			data-slot="work-teammate-question"
			aria-label={reply}
			className="grid min-w-0 gap-2 text-xs leading-[18px] wrap-anywhere"
		>
			<h3 className="m-0 text-sm font-medium">{t("work.teammate.title", { name })}</h3>
			{follows && <p className="m-0 whitespace-pre-wrap border-s-2 ps-2 text-muted-foreground">
				{t("work.teammate.follows", { text: visibleTeammateText(follows) })}
			</p>}
			{!asked && <span className="text-muted-foreground">{t("work.teammate.message", { agent })}</span>}
			<TeamMessageContent body={asked ? teammateQuote(teammate, question) : prompt} literalQuote mentions={[]} viewer="" />
			{draft !== undefined && (
				<div className="grid min-w-0 gap-1">
					{reviewing && combined && <span role="status" className="text-status-warn">{t("work.teammate.combined")}</span>}
					<span className="font-medium">{reply}</span>
					{source && <span className="text-muted-foreground">{source}</span>}
					<Textarea
						aria-label={reply}
						value={draft}
						rows={3}
						readOnly={busy}
						onChange={(event) => (reviewing ? setEdited : setOwn)(visibleTeammateText(event.target.value))}
					/>
					{warning && <span role="status" className="text-status-warn">{warning}</span>}
				</div>
			)}
			{asked && draft === undefined && <span role="status" className="text-muted-foreground">{t("work.teammate.wait", { agent })}</span>}
			{blocked && !asked && own === undefined && <span role="status">{t("work.teammate.blocked", { agent })}</span>}
			{draft === undefined && posts?.map((post) => (
				<div key={post.id} className="grid gap-1">
					<p className="m-0 whitespace-pre-wrap">{visibleTeammateText(post.body)}</p>
					<Button type="button" size="xs" variant="outline" disabled={busy} onClick={() => choose(post)}>
						{t("work.teammate.choose", { agent })}
					</Button>
				</div>
			))}
			{notice && <TeamInlineNotice notice={notice} />}
			<ChoiceGroup label={reply} offered={[prompt, agent, asked, words, outgoing, warning]}>
				{outgoing !== undefined ? (
					<Button type="button" size="xs" wrap aria-busy={checking || undefined}
						disabled={busy || checking || !draft?.trim()} onClick={() => void run(() => onSend(outgoing))}>
						{t("work.teammate.send", { name })}
					</Button>
				) : !asked && (
					<Button type="button" size="xs" wrap disabled={busy || blocked} onClick={() => void run(() => onAsk(prompt))}>
						{t("work.teammate.ask", { agent })}
					</Button>
				)}
				<Button type="button" size="xs" wrap variant="outline" disabled={busy} onClick={() => setOwn(own === undefined ? "" : undefined)}>
					{own === undefined ? t("work.teammate.myself") : t("common.cancel")}
				</Button>
				<Button type="button" size="xs" wrap variant="ghost" disabled={busy} onClick={onDismiss}>
					{t("work.teammate.dismiss")}
				</Button>
			</ChoiceGroup>
		</section>
	);
}
