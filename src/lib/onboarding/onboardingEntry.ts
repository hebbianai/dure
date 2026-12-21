/** Existing first-run entrypoints now open the same Work draft. */
import { requestQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { useStore } from "@/store";

/** An explicit command opens New. Restored import recovery stays available. */
export function openOnboardingPanel(_desktopId: string): void {
	requestQuickDispatch();
}

/** Keep the legacy dismissal for clients that predate first-start cards. */
export function markOnboardingDismissed(): void {
	const store = useStore.getState();
	if (store.uiPrefs.onboardingDismissed) return;
	store.setUiPrefs({ onboardingDismissed: true });
}
