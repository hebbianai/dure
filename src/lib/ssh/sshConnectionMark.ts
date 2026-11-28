import type { SshState } from "@/types";

/** An SSH transport's state as a person reads it. This is not an agent's
 * status: it keeps its own small dot apart from the agent status marks. */
export type SshConnection = "connecting" | "connected" | "closed";

/** The connection dot and its words, one row per state. Connecting pulses
 * until it settles. */
export const SSH_CONNECTION_MARK: Readonly<
	Record<
		SshConnection,
		{
			readonly tone: "run" | "warn" | "muted";
			readonly pulse: boolean;
			readonly labelKey: string;
		}
	>
> = {
	connected: { tone: "run", pulse: false, labelKey: "common.connected" },
	connecting: { tone: "warn", pulse: true, labelKey: "common.connecting" },
	closed: { tone: "muted", pulse: false, labelKey: "common.disconnected" },
};

/** The transport state of a terminal's SSH stream. */
export function sshConnection(state: SshState): SshConnection {
	if (state === "connected") return "connected";
	if (state === "connecting" || state === "reconnecting") return "connecting";
	return "closed";
}
