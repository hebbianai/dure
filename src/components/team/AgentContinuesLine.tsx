// The line of an agent that goes on by itself: when, and after a passing fault
// (#4529) why its answer was cut off, with the person's two choices.
import { useState } from "react";
import { agentRecoveryText } from "@/components/agents/AgentRow";
import { useIndexedAgent } from "@/components/agents/useAgentIndex";
import { NowLine } from "@/components/team/NowLine";
import { Button } from "@/components/ui/button";
import type { RecoveryFault, RecoveryFaultCause } from "@/lib/agents/accountRecoveryContract";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { refreshAgentRecovery } from "@/lib/agents/agentRecoveryWaitRuntime";
import { type MessageKey, t } from "@/lib/i18n";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import { errorMessage } from "@/lib/errorMessage";
import type { Agent } from "@/types";

const CAUSE: Readonly<Record<RecoveryFaultCause, MessageKey>> = {
	connection_lost: "agents.recovery.fault.connectionLost",
	overloaded: "agents.recovery.fault.overloaded",
	server_error: "agents.recovery.fault.serverError",
};

export function AgentContinuesLine({ atMs, fault }: { atMs: number; fault?: RecoveryFault }) {
	const agent = useIndexedAgent(fault?.agentId ?? "");
	return (
		<NowLine>
			<span className="min-w-0">
				{fault?.cause && `${t(CAUSE[fault.cause])} `}
				{agentRecoveryText({ continuesAtMs: atMs, fault })}
			</span>
			{fault && agent && <FaultChoice key={fault.attemptId} agent={agent} fault={fault} />}
		</NowLine>
	);
}

/** Its backend goes on or stays stopped, and the list read after it says what
 * holds: a press that came too late changes nothing. */
function FaultChoice({ agent, fault }: { agent: Agent; fault: RecoveryFault }) {
	const [sent, setSent] = useState(false);
	const [failed, setFailed] = useState<string>();
	const choose = async (goOn: boolean) => {
		const profile = agentBackendProfileId(agent);
		setSent(true);
		setFailed(undefined);
		try {
			await createAccountRecoveryClient(profile).settleFault(fault, goOn);
			refreshAgentRecovery(profile);
		} catch (error) {
			setFailed(errorMessage(error));
			setSent(false);
		}
	};
	return (
		<>
			<Button type="button" size="xs" variant="outline" className="shrink-0" disabled={sent} onClick={() => void choose(true)}>
				{t("agents.recovery.goOnNow")}
			</Button>
			<Button type="button" size="xs" variant="ghost" className="shrink-0" disabled={sent} onClick={() => void choose(false)}>
				{t("agents.recovery.leaveStopped")}
			</Button>
			{failed && (
				<span role="status" className="min-w-0 text-status-error">
					{failed}
				</span>
			)}
		</>
	);
}
