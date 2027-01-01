import { type ReactNode, useState } from "react";
import { useNowTick } from "@/components/spaces/useNowTick";
import { DialogDescription } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Segmented } from "@/components/ui/segmented";
import { t, tAround } from "@/lib/i18n";
import { answerTimes } from "@/lib/team/askCard";
import { formatMoment } from "@/lib/ui/moment";

export function untilTime(ms: number) {
	return formatMoment("secretUntil", { dateStyle: "medium", timeStyle: "short" }, ms);
}

export function SecretTime({ atMs, words, agent, server, text }: {
	atMs: number;
	words?: string;
	agent?: string;
	server?: string;
	text?: string;
}) {
	const [before, after] = words ? tAround(words, "time", server ? { server } : agent ? { agent } : undefined) : [];
	return <>{before}<time className="tabular-nums whitespace-nowrap" dateTime={new Date(atMs).toISOString()}>
		{text ?? untilTime(atMs)}
	</time>{after}</>;
}

export function SecretLifetime({ clock, agent, scope, children }: {
	clock: { nowMs: number; received: number };
	agent: string;
	scope: "answer" | "offer";
	children: (ready: boolean, deadline?: number) => ReactNode;
}) {
	const [choice, choose] = useState<{ local: string; at: number }>();
	const tick = useNowTick(choice !== undefined);
	const offer = scope === "offer";
	const Restart = offer ? DialogDescription : "p";
	const backendTime = (at: number) => clock.nowMs + Math.max(0, at - clock.received);
	const { min, max, deadline } = answerTimes(backendTime(tick), choice?.local, choice?.at);
	return <>
		<Restart className="m-0 text-muted-foreground">{t("team.secret.restart")}</Restart>
		<Segmented
			variant="pills" size="sm"
			aria-label={t(offer ? "team.secret.sendFirst" : "team.secret.give")}
			value={choice === undefined ? "once" : "until"}
			options={[{ value: "once", label: t("team.secret.once") }, { value: "until", label: t("team.secret.until") }]}
			onChange={(value) => {
				const at = backendTime(Date.now());
				choose(value === "until" ? choice ?? { local: answerTimes(at).initial, at } : undefined);
			}}
		/>
		{offer && !choice && <p className="m-0 break-words">{t("team.secret.onceFor", { agent })}</p>}
		{choice !== undefined && <>
			<Input type="datetime-local" aria-label={t("team.secret.until")} min={min} max={max}
				value={choice.local} onChange={(event) => choose({ local: event.target.value, at: backendTime(Date.now()) })} />
			<p className="m-0 break-words" role="status">{deadline === undefined ? t("team.secret.invalidTime")
				: <SecretTime words={offer ? "team.secret.untilAny" : "team.secret.untilFor"} agent={agent} atMs={deadline} />}</p>
		</>}
		{children(choice === undefined || deadline !== undefined, deadline)}
	</>;
}
