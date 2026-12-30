import { useCallback, useEffect, useRef, useState } from "react";
import type { AccountUsageByAgentProvider } from "../../../cli/lib/contracts/account-usage-by-agent.mjs";
import {
	type AccountUsageByAgentReadResult,
	readAccountUsageByAgent,
} from "@/lib/ipc/dureAccountUsageByAgent";
import {
	type DureBackendProfileSummary,
	listDureBackendProfilesIfAny,
} from "@/lib/ipc/dureBackendProfiles";
import {
	type AgentUsageHours,
	type AgentUsageReportView,
	buildAgentUsageReport,
	DEFAULT_AGENT_USAGE_HOURS,
} from "@/lib/usage/agentUsageReport";

export type AgentUsageLoadState =
	| { readonly phase: "idle" }
	| { readonly phase: "loading" }
	| { readonly phase: "noBackend" }
	| { readonly phase: "unsupported" }
	| { readonly phase: "failed"; readonly message: string }
	| { readonly phase: "ready"; readonly report: AgentUsageReportView };

export interface UseAgentUsageByAgentOptions {
	readonly providerId?: AccountUsageByAgentProvider;
	readonly initialHours?: AgentUsageHours;
	readonly initialBackendId?: string;
	readonly listProfiles?: typeof listDureBackendProfilesIfAny;
	readonly readUsage?: typeof readAccountUsageByAgent;
}

function defaultBackendId(
	profiles: readonly DureBackendProfileSummary[],
	preferred?: string,
): string | null {
	if (preferred && profiles.some((profile) => profile.id === preferred)) {
		return preferred;
	}
	const fallback =
		profiles.find((profile) => profile.default) ??
		profiles.find((profile) => profile.id === "local") ??
		profiles[0];
	return fallback?.id ?? null;
}

/**
 * On-demand state for the Usage by agent section. Loads backend profiles and
 * queries one selected backend only while mounted, with generation fencing so
 * stale responses after switching host, span, or provider are discarded.
 */
export function useAgentUsageByAgent({
	providerId,
	initialHours = DEFAULT_AGENT_USAGE_HOURS,
	initialBackendId,
	listProfiles = listDureBackendProfilesIfAny,
	readUsage = readAccountUsageByAgent,
}: UseAgentUsageByAgentOptions) {
	const [profiles, setProfiles] = useState<readonly DureBackendProfileSummary[]>(
		[],
	);
	const [profilesLoaded, setProfilesLoaded] = useState(false);
	const [selectedBackendId, setSelectedBackendId] = useState<string | null>(
		initialBackendId ?? null,
	);
	const [hours, setHours] = useState<AgentUsageHours>(initialHours);
	const [state, setState] = useState<AgentUsageLoadState>({ phase: "loading" });

	const loadSeq = useRef(0);
	const abortRef = useRef<AbortController | null>(null);

	useEffect(() => {
		let cancelled = false;
		void listProfiles()
			.then((listed) => {
				if (cancelled) return;
				setProfiles(listed);
				setSelectedBackendId((current) =>
					defaultBackendId(listed, current ?? initialBackendId),
				);
				setProfilesLoaded(true);
				if (listed.length === 0) {
					setState({ phase: "noBackend" });
				}
			})
			.catch((error: unknown) => {
				if (cancelled) return;
				setProfilesLoaded(true);
				setState({
					phase: "failed",
					message: error instanceof Error ? error.message : String(error),
				});
			});
		return () => {
			cancelled = true;
		};
	}, [initialBackendId, listProfiles]);

	const load = useCallback(
		(backendId: string, forHours: AgentUsageHours) => {
			const seq = ++loadSeq.current;
			abortRef.current?.abort();
			const controller = new AbortController();
			abortRef.current = controller;
			setState({ phase: "loading" });

			void readUsage({
				profileId: backendId,
				hours: forHours,
				providerId,
				compare: true,
				signal: controller.signal,
			})
				.then((result: AccountUsageByAgentReadResult) => {
					if (seq !== loadSeq.current || controller.signal.aborted) return;
					if (result.kind === "unsupported") {
						setState({ phase: "unsupported" });
						return;
					}
					setState({
						phase: "ready",
						report: buildAgentUsageReport(result.snapshot, {
							compareSupported: result.compareSupported,
							modelsSupported: result.modelsSupported,
						}),
					});
				})
				.catch((error: unknown) => {
					if (seq !== loadSeq.current || controller.signal.aborted) return;
					setState({
						phase: "failed",
						message: error instanceof Error ? error.message : String(error),
					});
				});
		},
		[providerId, readUsage],
	);

	useEffect(() => {
		if (!profilesLoaded) return;
		if (!selectedBackendId) {
			if (profiles.length === 0) setState({ phase: "noBackend" });
			return;
		}
		load(selectedBackendId, hours);
		return () => {
			loadSeq.current += 1;
			abortRef.current?.abort();
		};
	}, [hours, load, profiles.length, profilesLoaded, selectedBackendId]);

	const reload = useCallback(() => {
		if (!selectedBackendId) return;
		load(selectedBackendId, hours);
	}, [hours, load, selectedBackendId]);

	return {
		profiles,
		selectedBackendId,
		setSelectedBackendId,
		hours,
		setHours,
		state,
		reload,
	};
}
