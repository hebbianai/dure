import type { DureBackendInvoke } from "./dureBackend";
import { createAgentSwitchClient } from "./dureAgentSwitch";

/** Whether one Agent stays awake however long it is idle (#3928). Its backend
 * owns the choice, which `dure runs keep-awake` changes too. */
export function createAgentKeepAwakeClient(profileId: string, invokeCommand?: DureBackendInvoke) {
	return createAgentSwitchClient(profileId, invokeCommand, {
		get: "agent_runtime.keep_awake.get",
		set: "agent_runtime.keep_awake.set",
		field: "keepAwake",
		code: "agent_keep_awake",
		answer: (keepAwake, routeAuthority) => ({ keepAwake, routeAuthority }),
	});
}
