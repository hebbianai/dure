import { useId, useState } from "react";
import { ActivityDot } from "@/components/agents/StatusBits";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { Button } from "@/components/ui/button";
import { Disclosure } from "@/components/ui/disclosure";
import { ErrorText } from "@/components/ui/error-text";
import { useWorkAgentProject } from "@/components/work/useWorkConversations";
import { currentLang, t, tAround } from "@/lib/i18n";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { appName, appServerLabel } from "@/lib/agents/appServerLabel";
import { useWorkStartQueueSshHosts } from "@/components/work/useWorkStartQueueAccounts";
import { answerAppWrite, type AppWriteChoice, type AppWriteRequest } from "@/lib/ipc/appWrites";
import { CHAT_GLASS_SURFACE } from "@/lib/ui/chatGlassSurface";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import { cn } from "@/lib/utils";
import type { Agent } from "@/types";

const choices = ["deny", "once", "always"] as const;
const labels = { deny: "agents.chat.deny", once: "agents.chat.allow", always: "agents.chat.allowAlways" };

function Arguments({ request }: { request: AppWriteRequest }) {
	return <pre className="select-text whitespace-pre-wrap rounded-md bg-muted p-2" dir="ltr">{request.arguments}</pre>;
}

export function WorkAppWrite({ request, requester, agentName: localName, stack }: {
	request: AppWriteRequest;
	requester?: Agent;
	agentName: string;
	stack: readonly string[];
}) {
	const { id, name, address, tool, description, status, answeredMs } = request;
	const checkout = useWorkAgentProject(requester);
	const { remote } = request;
	const hosts = useWorkStartQueueSshHosts();
	const server = remote ? appServerLabel(remote.target, hosts) : "";
	const agent = remote ? t("settings.apps.onServer", { name: appName(remote.agent), server }) : localName;
	const project = remote ? t("settings.apps.onServer", { name: appName(remote.project), server })
		: (checkout?.kind === "local" && checkout.name) || request.projectId;
	const canSave = !remote && !request.repeat;
	const heading = useId();
	const today = useLocalDayTick();
	const [busy, setBusy] = useState(false);
	const [failure, setFailure] = useState<string>();
	const { held, answers, pressHandlers } = useHeldAnswers(stack, [agent, project, request.repeat, request.destructive, request.toolChanged]);
	const [beforeAgent, afterAgent] = tAround(request.destructive ? "work.appWrite.warning" : "work.appWrite.request", "agent");
	const [beforeProject, afterProject] = tAround("work.appWrite.question", "project");
	const [beforeScope, afterScope] = tAround("work.appWrite.scope", "project", { tool });
	const answer = async (choice: AppWriteChoice) => {
		setBusy(true);
		setFailure(undefined);
		try {
			// The desktop's next snapshot says what was decided, even when
			// another window answered first or the session ended.
			if (!await answerAppWrite(id, choice)) {
				setFailure(t("work.appWrite.offline", { button: t(labels[choice]) }));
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
					{remote && <p className="text-muted-foreground">{t("work.appWrite.serverNames", { server })}</p>}
					{request.toolChanged && <p className="text-status-warn">{t("work.appWrite.toolChanged")}</p>}
					{request.repeat && <p className="text-status-warn">{t("work.appWrite.repeat")}</p>}
					{description && <div>
						<p className="text-muted-foreground">{t("work.appWrite.fromService")}</p>
						<p className="whitespace-pre-wrap" dir="auto">{description}</p>
					</div>}
					<Arguments request={request} />
					{canSave && (
						<div>
							<p>{beforeScope}<bdi>{project}</bdi>{afterScope}</p>
							{request.destructive && <p className="text-status-warn">{t("work.appWrite.destructive")}</p>}
						</div>
					)}
					<p className="font-medium">{beforeProject}<bdi>{project}</bdi>{afterProject}</p>
					<ErrorText>{failure}</ErrorText>
					<div className="mt-1 flex flex-wrap gap-2">
						{choices.map((choice) => (choice !== "always" || canSave) && (
							<Button key={choice} type="button" size="sm" variant={choice === "once" ? "default" : "outline"}
								aria-disabled={held || undefined} disabled={busy}
								onClick={(event) => { if (answers(event)) void answer(choice); }}>
								{t(labels[choice])}
							</Button>
						))}
					</div>
				</>
			) : (
				<p role="status" className={status === "uncertain" ? "text-status-warn" : undefined}>
					{request.saved ? t("work.appWrite.saved") : status === "disconnected" && remote
						? t("work.appWrite.disconnected", { server })
						: t(`work.appWrite.${status}`, { agent, name })}
					{answeredMs !== null && (status === "allowed" || status === "denied") && <span className="text-muted-foreground"> · {dayAndClockIn(currentLang(), answeredMs, today)}</span>}
					{request.saved === false && <span className="block text-status-warn">{t("work.appWrite.notSaved")}</span>}
				</p>
			)}
		</section>
	);
}

/** Keep the latest call visible without letting history fill the conversation
 * or push a new approval below it. Only the desktop can supply these rows. */
export function WorkAppWriteHistory({ actions, agent }: { actions: readonly AppWriteRequest[]; agent: string }) {
	const today = useLocalDayTick();
	const [latest, ...earlier] = actions.flatMap((request) => {
		const { ruleId, status, name, tool } = request;
		if (!ruleId) return [];
		const warn = status === "refused" || status === "uncertain";
		const time = dayAndClockIn(currentLang(), request.answeredMs ?? request.askedMs, today);
		return (
			<Disclosure key={request.id} className="shrink-0 [overflow-wrap:anywhere]" summaryClassName="min-h-6 [&>span]:whitespace-normal"
				label={<>
					<bdi>{agent}</bdi> · <bdi>{name}</bdi> · <code>{tool}</code>
					<span className="text-muted-foreground">
						{" · "}{status === "allowed" || warn ? t("work.appWrite.automatic") : t(`work.appWrite.${status}`, { agent, name })} · {time}
					</span>
					{warn && <span className="block text-status-warn">{t(`work.appWrite.${status}`)}</span>}
				</>}>
				<p dir="ltr" className="mb-1 text-muted-foreground">{request.address}</p>
				<Arguments request={request} />
				<Button type="button" variant="link" size="xs" className="px-0" onClick={() => openSettingsPage("apps", { appRuleId: ruleId })}>
					{t("work.appWrite.showRule")}
				</Button>
			</Disclosure>
		);
	}).reverse();
	return <>
		{latest}
		{earlier.length > 0 && (
			<Disclosure className="shrink-0" label={t("work.appWrite.earlier", { count: earlier.length })}>
				{earlier}
			</Disclosure>
		)}
	</>;
}
