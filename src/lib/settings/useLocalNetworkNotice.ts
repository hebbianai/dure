import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { openPrivacyPane } from "@/lib/ipc";
import {
	macosLocalNetworkStatus,
	requestMacosLocalNetwork,
} from "@/lib/ipc/macosLocalNetwork";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { onLocalBackendUp } from "@/lib/platform/previousBackend";
import {
	hasLocalAgentOrTerminal,
	localNetworkNoticeMode,
	normalizeStarterBuildUuid,
	probeLocalNetworkUntilAllowed,
} from "@/lib/settings/localNetworkNotice";
import { isMacPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { useStore } from "@/store";

type NoticeStep = "ask" | "blocked" | "closed";

export interface LocalNetworkNoticeState {
	readonly step: "ask" | "blocked";
	readonly reshown: boolean;
	readonly busy: boolean;
	readonly failed: boolean;
	readonly onContinue: () => void;
	readonly onNotNow: () => void;
	readonly onOpenSettings: () => void;
	readonly onClose: () => void;
}

/** Records that the person answered the macOS Local Network notice (or
 * triggered the starter prompt from Settings) for `starterBuild`. Final for
 * that starter build across launches (#4060). */
export function markLocalNetworkNoticeAnswered(
	starterBuild?: string | null,
): void {
	const normalized = normalizeStarterBuildUuid(starterBuild);
	useStore.getState().setUiPrefs({
		localNetworkNoticeAnswered: true,
		...(normalized ? { localNetworkNoticeStarterBuild: normalized } : {}),
	});
}

/** macOS Local Network notice state for the main window (#4060).
 * Shows once per session starter build when the local backend runs under Dure's
 * starter and the person has an agent or terminal on this Mac. "Not now" is
 * final for that starter build; Settings keeps the Request access button. */
export function useLocalNetworkNotice(
	enabled: boolean,
): LocalNetworkNoticeState | null {
	const answered = useStore(
		(state) => state.uiPrefs.localNetworkNoticeAnswered === true,
	);
	const answeredStarterBuild = useStore(
		(state) => state.uiPrefs.localNetworkNoticeStarterBuild,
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

	const [starterStatus, setStarterStatus] = useState<{
		underStarter: boolean;
		starterBuild: string | null;
	}>({ underStarter: false, starterBuild: null });
	const [step, setStep] = useState<NoticeStep>("ask");
	const [busy, setBusy] = useState(false);
	const [failed, setFailed] = useState(false);
	const [backendUpTick, setBackendUpTick] = useState(0);
	const requestingRef = useRef(false);
	const abortRef = useRef<AbortController | null>(null);
	const mountedRef = useRef(true);

	useEffect(() => {
		mountedRef.current = true;
		return () => {
			mountedRef.current = false;
			abortRef.current?.abort();
			abortRef.current = null;
		};
	}, []);

	useEffect(() => {
		if (!enabled || !isMacPlatform()) return;
		return onLocalBackendUp(() => {
			setBackendUpTick((tick) => tick + 1);
		});
	}, [enabled]);

	const localBackendReachable =
		localBackendKind === "current" || localBackendKind === "behind";
	const shouldProbe =
		enabled &&
		isMacPlatform() &&
		hasLocalWork &&
		step === "ask" &&
		localBackendReachable;

	useEffect(() => {
		if (enabled && hasLocalWork) return;
		abortRef.current?.abort();
		abortRef.current = null;
		requestingRef.current = false;
		setBusy(false);
		if (!hasLocalWork) {
			setStep((current) => (current === "blocked" ? "ask" : current));
		}
	}, [enabled, hasLocalWork]);

	useEffect(() => {
		if (!shouldProbe) {
			if (!hasLocalWork || !isMacPlatform()) {
				setStarterStatus({ underStarter: false, starterBuild: null });
			}
			return;
		}
		let active = true;
		macosLocalNetworkStatus()
			.then((status) => {
				if (active && !requestingRef.current) {
					setStarterStatus({
						underStarter: status.underStarter,
						starterBuild: status.starterBuild,
					});
				}
			})
			.catch(() => {
				if (active && !requestingRef.current) {
					setStarterStatus({ underStarter: false, starterBuild: null });
				}
			});
		return () => {
			active = false;
		};
	}, [
		shouldProbe,
		hasLocalWork,
		localBackendVersion,
		localBackendKind,
		backendUpTick,
	]);

	const mode = localNetworkNoticeMode({
		answered,
		answeredStarterBuild,
		currentStarterBuild: starterStatus.starterBuild,
	});
	const activeStarterBuildRef = useRef<string | null>(null);
	activeStarterBuildRef.current = starterStatus.starterBuild;

	const onContinue = useCallback(() => {
		if (requestingRef.current) return;
		requestingRef.current = true;
		const controller = new AbortController();
		abortRef.current = controller;
		setBusy(true);
		setFailed(false);
		probeLocalNetworkUntilAllowed({
			requestOnce: () => requestMacosLocalNetwork(),
			signal: controller.signal,
		})
			.then((result) => {
				if (
					!mountedRef.current ||
					controller.signal.aborted ||
					result.outcome === "cancelled"
				) {
					return;
				}
				if (result.outcome === "not_under_starter") {
					// Keep `step` as "ask" so a later backend restart under the
					// verified starter can re-probe cleanly.
					setStarterStatus({ underStarter: false, starterBuild: null });
					return;
				}
				if (result.outcome === "error") {
					setFailed(true);
					return;
				}
				markLocalNetworkNoticeAnswered(
					result.starterBuild ?? activeStarterBuildRef.current,
				);
				setStep(result.outcome === "allowed" ? "closed" : "blocked");
			})
			.finally(() => {
				if (abortRef.current === controller) {
					abortRef.current = null;
					requestingRef.current = false;
					if (mountedRef.current) setBusy(false);
				}
			});
	}, []);

	const onNotNow = useCallback(() => {
		abortRef.current?.abort();
		abortRef.current = null;
		requestingRef.current = false;
		setBusy(false);
		markLocalNetworkNoticeAnswered(activeStarterBuildRef.current);
		setStep("closed");
	}, []);

	const onOpenSettings = useCallback(() => {
		openPrivacyPane("Privacy_LocalNetwork").catch(() => {});
	}, []);

	const onClose = useCallback(() => {
		setStep("closed");
	}, []);

	if (!enabled || !isMacPlatform()) return null;
	if (step === "blocked" && hasLocalWork) {
		return {
			step: "blocked",
			reshown: false,
			busy: false,
			failed: false,
			onContinue,
			onNotNow,
			onOpenSettings,
			onClose,
		};
	}
	if (
		step === "ask" &&
		mode !== "hidden" &&
		hasLocalWork &&
		starterStatus.underStarter
	) {
		return {
			step: "ask",
			reshown: mode === "reshown",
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
