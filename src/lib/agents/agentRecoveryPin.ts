/**
 * Keeping one Agent on its account (#1285): the pin its backend's recovery
 * honours at a usage limit, which `dure run --no-recovery`, `dure runs
 * recovery`, the desktop's account menu and the phone change.
 *
 * The backend owns the pin. Every screen here writes it through
 * [`writeAgentRecoveryPin`], which then asks the recovery runtime to read
 * that backend again, so rows here and on the phone show the new pin without
 * waiting for the next refresh.
 */

import type { RecoveryPin } from "@/lib/agents/accountRecoveryContract";
import { refreshAgentRecovery } from "@/lib/agents/agentRecoveryWaitRuntime";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";

/** The two calls a pin takes; tests replace them. */
export type RecoveryPinClient = Pick<
	ReturnType<typeof createAccountRecoveryClient>,
	"pin" | "setPin"
>;

/**
 * Keep the Agent on its account, or let recovery move it again, on the
 * backend profile that owns its recovery.
 *
 * The write goes to the backend generation that served `routeAuthority`: the
 * one a menu read the pin from as it opened. Without one, the pin is read
 * first for it.
 */
export async function writeAgentRecoveryPin(
	backendProfileId: string,
	agentId: string,
	pinned: boolean,
	{
		client = createAccountRecoveryClient,
		routeAuthority,
	}: {
		client?: (backendProfileId: string) => RecoveryPinClient;
		routeAuthority?: DureBackendRouteAuthorityV1;
	} = {},
): Promise<RecoveryPin> {
	const recovery = client(backendProfileId);
	const authority =
		routeAuthority ?? (await recovery.pin(agentId)).routeAuthority;
	const pin = await recovery.setPin(agentId, pinned, authority);
	refreshAgentRecovery(backendProfileId);
	return pin;
}
