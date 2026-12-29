// The line of an agent that goes on by itself: when, and after a passing fault
// (#4529) why its answer was cut off, with the person's two choices.
import { useState } from "react";
import { agentRecoveryText } from "@/components/agents/AgentRow";
import { useIndexedAgent } from "@/components/agents/useAgentIndex";
import { NowLine } from "@/components/team/NowLine";
import { Button } from "@/components/ui/button";
import type { RecoveryFault, RecoveryFaultCause } from "@/lib/agents/accountRecoveryContract";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { refreshAgentRecovery } from "@/lib/agents/agentRecoveryWaitRuntime";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { currentLang, t } from "@/lib/i18n";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import { errorMessage } from "@/lib/payloadGuards";
import { momentLabelIn } from "@/lib/ui/clockMoment";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import type { Agent, Provider } from "@/types";

const CAUSE: Readonly<Record<RecoveryFaultCause, string>> = {
	connection_lost: "agents.recovery.fault.connectionLost",
	overloaded: "agents.recovery.fault.overloaded",
	server_error: "agents.recovery.fault.serverError",
};

/** The line speaks in whole sentences, where a row has only words. */
function faultText(atMs: number, { cause, unreached }: RecoveryFault): string {
	const when = unreached
		? t("agents.recovery.goesOnOnceReached")
		: t("agents.recovery.goesOnAt", { time: clockTimeLabel(atMs, currentLang()) });
	return cause ? t("agents.recovery.afterCause", { cause: t(CAUSE[cause]), when }) : when;
}

/** Where an agent whose provider `from` and the other one are both at their
 * limits goes on, and when (#2857). */
export function goesOnElsewhereText({ from, to }: { readonly from: Provider; readonly to: Provider }, atMs: number): string {
	return t("agents.chat.recovery.continuesOn", {
		from: PROVIDERS[from].label,
		to: PROVIDERS[to].label,
		time: unbrokenTime(atMs),
	});
}

/** The same in a row's few words. */
export function goesOnElsewhereRowText(to: Provider, atMs: number): string {
	return t("agents.row.continuesOn", { to: PROVIDERS[to].label, time: unbrokenTime(atMs) });
}

/** The moment, which no line end splits. */
function unbrokenTime(atMs: number): string {
	return momentLabelIn(currentLang(), atMs, Date.now())
		.replace(/ /g, "\u00a0")
		// Chinese, Japanese and Korean break between any two characters.
		.replace(/[\u3040-\u30ff\u4e00-\u9fff\uac00-\ud7af]/g, "\u2060$&\u2060")
		.replace(/^\u2060|\u2060$/g, "");
}

export function AgentContinuesLine({ atMs, fault, agent }: { atMs: number; fault?: RecoveryFault; agent?: Agent }) {
	const to = useAgentAttention((state) => (agent ? state.recoveryResumesOn[agent.id] : undefined));
	const words = agent && to ? goesOnElsewhereText({ from: agent.provider, to }, atMs) : agentRecoveryText({ continuesAtMs: atMs });
	return (
		<NowLine wraps>
			{fault ? <FaultWait atMs={atMs} fault={fault} /> : <span className="min-w-0">{words}</span>}
		</NowLine>
	);
}

/** That line's words and choices, for a line of the surface's own. */
export function FaultWait({ atMs, fault }: { atMs: number; fault: RecoveryFault }) {
	const agent = useIndexedAgent(fault.agentId);
	return (
		<>
			<span className="min-w-0">{faultText(atMs, fault)}</span>
			{agent && <FaultChoice key={fault.attemptId} agent={agent} fault={fault} />}
		</>
	);
}

/** Its backend goes on or stays stopped, and the list read after it says what
 * holds: a press that came too late changes nothing. */
function FaultChoice({ agent, fault }: { agent: Agent; fault: RecoveryFault }) {
	const [sending, setSending] = useState(false);
	// It may still wait until the provider can be reached.
	const [goesOn, setGoesOn] = useState(false);
	const [failed, setFailed] = useState<string>();
	const choose = async (goOn: boolean) => {
		const profile = agentBackendProfileId(agent);
		setSending(true);
		setFailed(undefined);
		try {
			setGoesOn((await createAccountRecoveryClient(profile).settleFault(fault, goOn)) && goOn);
			refreshAgentRecovery(profile);
		} catch (error) {
			setFailed(errorMessage(error));
		}
		setSending(false);
	};
	return (
		// Under the words where both do not fit on one line.
		<span className="flex min-w-0 flex-wrap items-baseline gap-x-1">
			<Button type="button" size="xs" variant="outline" className="shrink-0 text-foreground" disabled={sending || goesOn} onClick={() => void choose(true)}>
				{t("agents.recovery.goOnNow")}
			</Button>
			<Button type="button" size="xs" variant="ghost" className="shrink-0" disabled={sending} onClick={() => void choose(false)}>
				{t("agents.recovery.leaveStopped")}
			</Button>
			{failed && (
				<span role="status" className="min-w-0 text-status-error">
					{failed}
				</span>
			)}
		</span>
	);
}
