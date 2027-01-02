import { useState } from "react";
import { ChoiceGroup } from "@/components/team/TeamChoices";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { useFlowRequest } from "@/components/team/flows/TeamFlowsContext";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { t } from "@/lib/i18n";
import type { TeamOutcome } from "@/lib/team/teamModel";
import { answerWarning, teammateName, teammateQuestion, visibleTeammateText } from "@/lib/work/teammateText";

/** Mounted per question. Only the owner can move words in either direction.
 * A late agent answer leaves a reply that the owner started alone. */
export function WorkTeammateQuestion({
	agentName, teammate, question, asked, answer, onAsk, onSend, onDismiss,
}: {
	agentName: string;
	teammate: string;
	question: string;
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
	const reviewing = asked && answer !== undefined && own === undefined;
	const draft = reviewing ? edited ?? visibleTeammateText(answer) : own;
	const source = reviewing ? t("work.teammate.source", { agent }) : undefined;
	const outgoing = source ? `${source}\n${draft}` : draft;
	const warning = outgoing && answerWarning(outgoing);
	const reply = t("work.teammate.reply", { name });
	return (
		<section
			data-slot="work-teammate-question"
			aria-label={reply}
			className="grid max-h-[45%] min-w-0 shrink-0 gap-2 overflow-y-auto border-b px-4 py-2 text-xs leading-[18px] wrap-anywhere"
		>
			<p className="m-0 select-text whitespace-pre-wrap [unicode-bidi:plaintext]">{prompt}</p>
			{draft !== undefined && (
				<div className="grid min-w-0 gap-1">
					{source && <span className="font-medium">{source}</span>}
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
			{notice && <TeamInlineNotice notice={notice} />}
			<ChoiceGroup label={reply} offered={[prompt, agent, asked, answer, own !== undefined]}>
				{outgoing !== undefined ? (
					<Button type="button" size="xs" wrap disabled={busy || !draft?.trim()} onClick={() => void run(() => onSend(outgoing))}>
						{t("work.teammate.send", { name })}
					</Button>
				) : !asked && (
					<Button type="button" size="xs" wrap disabled={busy} onClick={() => void run(() => onAsk(prompt))}>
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
