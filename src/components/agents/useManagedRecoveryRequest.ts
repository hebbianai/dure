import { useCallback, useEffect, useState } from "react";
import { sameHmuxManagedLaunchBinding } from "@/lib/terminal/managedBindingEquality";
import {
	type HmuxManagedPaneBindingV1,
	isLocalHmuxManagedBinding,
	type TerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import { subscribeManagedRecovery } from "@/lib/workspace/pane/paneMenuSignals";

/** A person's request to choose a pane's conversation again. */
export interface ManagedRecoveryRequest {
	readonly requested: boolean;
	clear(): void;
}

/** Keeps that request for the pane that asks (its menu, a failed Rehost),
 * until it is answered, withdrawn or the pane's binding is replaced. The pane
 * owns it, so it outlasts a change between the terminal and the status card. */
export function useManagedRecoveryRequest(
	panelId: string,
	binding: TerminalPaneBindingV1 | undefined,
): ManagedRecoveryRequest {
	const managedBinding = isLocalHmuxManagedBinding(binding)
		? binding
		: undefined;
	const [requestedFor, setRequestedFor] = useState<HmuxManagedPaneBindingV1>();
	useEffect(
		() =>
			subscribeManagedRecovery(panelId, () =>
				setRequestedFor(
					managedBinding
						? {
								...managedBinding,
								...(managedBinding.stopFence
									? { stopFence: { ...managedBinding.stopFence } }
									: {}),
							}
						: undefined,
				),
			),
		[managedBinding, panelId],
	);
	return {
		requested: Boolean(
			managedBinding &&
				requestedFor &&
				sameHmuxManagedLaunchBinding(managedBinding, requestedFor),
		),
		clear: useCallback(() => setRequestedFor(undefined), []),
	};
}
