// OnboardingPanel's designated store-wiring point (cluster wiring hook).
// Every global-store subscription the onboarding pane needs lives here; the
// component consumes the returned values and keeps rendering only. Each
// selector stays its own useStore subscription so rerender semantics match
// the previous inline wiring exactly.
import { useStore } from "@/store";

export function useOnboardingPanelState() {
	const projects = useStore((s) => s.projects);
	const installedAgents = useStore((s) => s.installedAgents);
	const accounts = useStore((s) => s.accounts);
	const activeAccounts = useStore((s) => s.activeAccounts);
	return {
		projects,
		installedAgents,
		accounts,
		activeAccounts,
	};
}

/** The first run is still on: no project yet and the guide not closed. The
 *  telemetry notice waits for this to end so the two do not compete. */
export function useOnboardingPending(): boolean {
	return useStore(
		(s) =>
			s.projects.length === 0 && !(s.uiPrefs?.onboardingDismissed ?? false),
	);
}
