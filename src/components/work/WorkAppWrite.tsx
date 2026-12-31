import { useId, useState } from "react";
import { ActivityDot } from "@/components/agents/StatusBits";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { useWorkAgentProject } from "@/components/work/useWorkConversations";
import { currentLang, t, tAround } from "@/lib/i18n";
import { answerAppWrite, type AppWriteRequest } from "@/lib/ipc/appWrites";
import { CHAT_GLASS_SURFACE } from "@/lib/ui/chatGlassSurface";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import { cn } from "@/lib/utils";
import type { Agent } from "@/types";

export function WorkAppWrite({ request, requester, agentName: agent, stack }: {
	request: AppWriteRequest;
	requester: Agent;
	agentName: string;
	stack: readonly string[];
}) {
	const { id, name, address, tool, description, status, answeredMs } = request;
	const checkout = useWorkAgentProject(requester);
	const project = (checkout?.kind === "local" && checkout.name) || request.projectId;
	const heading = useId();
	const today = useLocalDayTick();
	const [busy, setBusy] = useState(false);
	const [failure, setFailure] = useState<string>();
	const { held, answers, pressHandlers } = useHeldAnswers(stack, [agent, project]);
	const [beforeAgent, afterAgent] = tAround("work.appWrite.warning", "agent");
	const [beforeProject, afterProject] = tAround("work.appWrite.question", "project");
	const answer = async (approve: boolean) => {
		setBusy(true);
		setFailure(undefined);
		try {
			// The desktop's next snapshot says what was decided, even when
			// another window answered first or the session ended.
			if (!await answerAppWrite(id, approve)) {
				setFailure(t("work.appWrite.offline", { button: t(approve ? "agents.chat.allow" : "agents.chat.deny") }));
				setBusy(false);
			}
		} catch {
			setFailure(t("work.appWrite.uncertain"));
		}
	};
	return (
		<section
			{...pressHandlers}
			aria-labelledby={heading}
			className={cn("flex min-w-0 shrink-0 flex-col gap-1.5 rounded-xl p-3 text-xs [overflow-wrap:anywhere]", CHAT_GLASS_SURFACE)}
		>
			<h3 id={heading} className="font-medium">
				{status === "waiting" && <ActivityDot activity="blocked" decorative />} <bdi>{name}</bdi> · <code>{tool}</code>
				{status === "waiting" && <span className="font-normal text-muted-foreground"> · {t("work.appWrite.asked", { time: dayAndClockIn(currentLang(), request.askedMs, today) })}</span>}
			</h3>
			<p className="text-muted-foreground" dir="ltr">{address}</p>
			{status === "waiting" ? (
				<>
					<p className="text-status-warn">{beforeAgent}<bdi>{agent}</bdi>{afterAgent}</p>
					{request.repeat && <p className="text-status-warn">{t("work.appWrite.repeat")}</p>}
					{description && <div>
						<p className="text-muted-foreground">{t("work.appWrite.fromService")}</p>
						<p className="whitespace-pre-wrap" dir="auto">{description}</p>
					</div>}
					<pre className="select-text whitespace-pre-wrap rounded-md bg-muted p-2" dir="ltr">{request.arguments}</pre>
					<p className="font-medium">{beforeProject}<bdi>{project}</bdi>{afterProject}</p>
					<ErrorText>{failure}</ErrorText>
					<div className="mt-1 flex flex-wrap gap-2">
						<Button type="button" size="sm" variant="outline" aria-disabled={held || undefined} disabled={busy}
							onClick={(event) => { if (answers(event)) void answer(false); }}>
							{t("agents.chat.deny")}
						</Button>
						<Button type="button" size="sm" aria-disabled={held || undefined} disabled={busy}
							onClick={(event) => { if (answers(event)) void answer(true); }}>
							{t("agents.chat.allow")}
						</Button>
					</div>
				</>
			) : (
				<p role="status" className={status === "uncertain" ? "text-status-warn" : undefined}>
					{t(`work.appWrite.${status}`, { agent, name })}
					{answeredMs !== null && (status === "allowed" || status === "denied") && <span className="text-muted-foreground"> · {dayAndClockIn(currentLang(), answeredMs, today)}</span>}
				</p>
			)}
		</section>
	);
}
