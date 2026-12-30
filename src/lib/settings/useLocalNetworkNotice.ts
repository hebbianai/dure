import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { openPrivacyPane } from "@/lib/ipc";
import {
	macosLocalNetworkStatus,
	requestMacosLocalNetwork,
} from "@/lib/ipc/macosLocalNetwork";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { onLocalBackendUp } from "@/lib/platform/previousBackend";
import { hasLocalAgentOrTerminal } from "@/lib/settings/localNetworkNotice";
import { isMacPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { useStore } from "@/store";

type NoticeStep = "ask" | "blocked" | "closed";

export interface LocalNetworkNoticeState {
	readonly step: "ask" | "blocked";
	readonly busy: boolean;
	readonly failed: boolean;
	readonly onContinue: () => void;
	readonly onNotNow: () => void;
	readonly onOpenSettings: () => void;
	readonly onClose: () => void;
}

/** Records that the person answered the one-time macOS Local Network notice
 * (or already triggered the starter prompt from Settings). Final across
 * launches (#4060). */
export function markLocalNetworkNoticeAnswered(): void {
	useStore.getState().setUiPrefs({ localNetworkNoticeAnswered: true });
}

/** One-time macOS Local Network notice state for the main window (#4060).
 * Shows once when the local backend runs under Dure's session starter and the
 * person has an agent or terminal on this Mac. "Not now" is final; Settings
 * keeps the Request access button. */
export function useLocalNetworkNotice(
	enabled: boolean,
): LocalNetworkNoticeState | null {
	const answered = useStore(
		(state) => state.uiPrefs.localNetworkNoticeAnswered === true,
	);
	const agents = useStore((state) => state.agents);
	const layouts = useStore((state) => state.layouts);
	const projects = useStore((state) => state.projects);
	const localBackendVersion = useBackendCompatibilityStore((state) =>
		state.localBackend && "version" in state.localBackend
			? state.localBackend.version
			: null,
	);
	const localBackendKind = useBackendCompatibilityStore(
		(state) => state.localBackend?.kind ?? null,
	);
	const hasLocalWork = useMemo(
		() => hasLocalAgentOrTerminal(agents, layouts, projects),
		[agents, layouts, projects],
	);

	const [underStarter, setUnderStarter] = useState(false);
	const [step, setStep] = useState<NoticeStep>("ask");
	const [busy, setBusy] = useState(false);
	const [failed, setFailed] = useState(false);
	const [backendUpTick, setBackendUpTick] = useState(0);
	const requestingRef = useRef(false);
	const mountedRef = useRef(true);

	useEffect(() => {
		mountedRef.current = true;
		return () => {
			mountedRef.current = false;
		};
	}, []);

	useEffect(() => {
		if (!enabled || !isMacPlatform() || answered) return;
		return onLocalBackendUp(() => {
			setBackendUpTick((tick) => tick + 1);
		});
	}, [enabled, answered]);

	const localBackendReachable =
		localBackendKind === "current" || localBackendKind === "behind";
	const shouldProbe =
		enabled &&
		isMacPlatform() &&
		!answered &&
		hasLocalWork &&
		step === "ask" &&
		localBackendReachable;

	useEffect(() => {
		if (!shouldProbe) {
			if (!answered && (!hasLocalWork || !isMacPlatform())) {
				setUnderStarter(false);
			}
			return;
		}
		let active = true;
		macosLocalNetworkStatus()
			.then((status) => {
				if (active) setUnderStarter(status.underStarter);
			})
			.catch(() => {
				if (active) setUnderStarter(false);
			});
		return () => {
			active = false;
		};
	}, [
		shouldProbe,
		answered,
		hasLocalWork,
		localBackendVersion,
		localBackendKind,
		backendUpTick,
	]);

	const onContinue = useCallback(() => {
		if (requestingRef.current) return;
		requestingRef.current = true;
		setBusy(true);
		setFailed(false);
		requestMacosLocalNetwork()
			.then((result) => {
				if (!mountedRef.current) return;
				if (!result.underStarter) {
					setUnderStarter(false);
					setStep("closed");
					return;
				}
				markLocalNetworkNoticeAnswered();
				setStep(result.sent ? "closed" : "blocked");
			})
			.catch(() => {
				if (mountedRef.current) setFailed(true);
			})
			.finally(() => {
				requestingRef.current = false;
				if (mountedRef.current) setBusy(false);
			});
	}, []);

	const onNotNow = useCallback(() => {
		markLocalNetworkNoticeAnswered();
		setStep("closed");
	}, []);

	const onOpenSettings = useCallback(() => {
		openPrivacyPane("Privacy_LocalNetwork").catch(() => {});
	}, []);

	const onClose = useCallback(() => {
		setStep("closed");
	}, []);

	if (!enabled || !isMacPlatform()) return null;
	if (step === "blocked") {
		return {
			step: "blocked",
			busy: false,
			failed: false,
			onContinue,
			onNotNow,
			onOpenSettings,
			onClose,
		};
	}
	if (step === "ask" && !answered && hasLocalWork && underStarter) {
		return {
			step: "ask",
			busy,
			failed,
			onContinue,
			onNotNow,
			onOpenSettings,
			onClose,
		};
	}
	return null;
}
