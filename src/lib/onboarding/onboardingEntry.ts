/** Existing first-run entrypoints now open the same Work draft. */
import { requestQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { shouldAutoOpenOnboarding } from "@/lib/onboarding/onboardingSteps";
import { useStore } from "@/store";

/** An explicit command opens New. Restored import recovery stays available. */
export function openOnboardingPanel(_desktopId: string): void {
	requestQuickDispatch();
}

/** A first start with no projects opens New with No project. */
export function maybeAutoOpenOnboarding(_desktopId: string): void {
	const state = useStore.getState();
	const open = shouldAutoOpenOnboarding({
		projectCount: state.projects.length,
		dismissed: state.uiPrefs.onboardingDismissed,
	});
	if (open) requestQuickDispatch();
}

/** 사용자가 가이드를 닫았다 — 다시 자동으로 띄우지 않는다. 저장하는 것은 이
 *  한 비트뿐이다(단계별 완료 플래그를 저장하면 실제 상태와 어긋난다). */
export function markOnboardingDismissed(): void {
	const store = useStore.getState();
	if (store.uiPrefs.onboardingDismissed) return;
	store.setUiPrefs({ onboardingDismissed: true });
}
