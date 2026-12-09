import { useEffect, useRef, useState } from "react";
import { useIndexedAgent } from "@/components/agents/useAgentIndex";
import {
	type RecoveryPinClient,
	writeAgentRecoveryPin,
} from "@/lib/agents/agentRecoveryPin";
import { agentRecoveryBackendProfileId } from "@/lib/agents/agentRecoveryWaitRuntime";
import { dureBackendCapabilityMissing } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { RECOVERY_BOUNDARY_CAPABILITY } from "@/lib/ipc/dureAccountRecovery";
import { useStore } from "@/store";

export type PinState =
	/** Not read yet, or being read as the menu opens. */
	| { readonly kind: "reading" }
	/** The Agent's backend predates pins: the menu offers none. */
	| { readonly kind: "unsupported" }
	| {
			readonly kind: "ready";
			/** Whether recovery keeps the Agent on its account at its next
			 * limit (`RecoveryPin.kept`), which the switch shows. */
			readonly kept: boolean;
			readonly routeAuthority: DureBackendRouteAuthorityV1;
			readonly saving: boolean;
	  }
	| { readonly kind: "failed" };

/** Whether the Agent's backend keeps it on its account, read each time the
 * menu opens: the backend owns the pin, and the CLI can change it too. Setting
 * it pins the Agent, or turns recovery on for it. */
export function useRecoveryPin(
	agentId: string,
	backendProfileId: string | undefined,
	open: boolean,
	client: (backendProfileId: string) => RecoveryPinClient,
) {
	const [state, setState] = useState<PinState>({ kind: "reading" });
	// The client is a seam, not a fact: a new one never reads again.
	const clientRef = useRef(client);
	clientRef.current = client;
	useEffect(() => {
		if (!open || !backendProfileId) return;
		let current = true;
		setState((previous) =>
			previous.kind === "ready" ? previous : { kind: "reading" },
		);
		clientRef
			.current(backendProfileId)
			.pin(agentId)
			.then(
				({ pin, routeAuthority }) => {
					if (current) {
						setState({
							kind: "ready",
							kept: pin.kept,
							routeAuthority,
							saving: false,
						});
					}
				},
				(error: unknown) => {
					if (current) {
						setState(
							dureBackendCapabilityMissing(error, RECOVERY_BOUNDARY_CAPABILITY)
								? { kind: "unsupported" }
								: { kind: "failed" },
						);
					}
				},
			);
		return () => {
			current = false;
		};
	}, [agentId, backendProfileId, open]);
	const set = async (pinned: boolean) => {
		if (state.kind !== "ready" || state.saving || !backendProfileId) return;
		setState({ ...state, saving: true });
		try {
			const pin = await writeAgentRecoveryPin(
				backendProfileId,
				agentId,
				pinned,
				{ client: clientRef.current, routeAuthority: state.routeAuthority },
			);
			setState({ ...state, kept: pin.kept, saving: false });
		} catch {
			setState({ kind: "failed" });
		}
	};
	return { state, set };
}

/** The backend profile that owns the Agent's recovery, the route a pin
 * takes: the same one recovery waits and runtime changes use. */
export function useAgentRecoveryBackendProfileId(
	agentId: string,
): string | undefined {
	const agent = useIndexedAgent(agentId);
	return useStore((store) =>
		agent ? agentRecoveryBackendProfileId(agent, store.projects) : undefined,
	);
}
