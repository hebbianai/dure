import { vi } from "vitest";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";

/** The launch selection a pane owns, before it hydrates unless patched, with
 * a spy for every command. A switch settles applied, as the pane's does. */
export function agentLaunchSelectionFixture(
	patch: Partial<AgentRuntimeLaunchSelectionView> = {},
): AgentRuntimeLaunchSelectionView {
	return {
		ownerKey: "fixture-runtime",
		loaded: false,
		hydrationError: false,
		model: null,
		effort: null,
		permissionMode: "default",
		switching: false,
		error: null,
		switchSelection: vi.fn<AgentRuntimeLaunchSelectionView["switchSelection"]>(
			async () => ({ outcome: "applied" }),
		),
		retryHydration: vi.fn(),
		dismissError: vi.fn(),
		...patch,
	};
}
