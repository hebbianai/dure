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

type ProfilesStatus = "loading" | "ready" | "failed";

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
	const [profilesStatus, setProfilesStatus] =
		useState<ProfilesStatus>("loading");
	const [selectedBackendId, setSelectedBackendId] = useState<string | null>(
		initialBackendId ?? null,
	);
	const [hours, setHours] = useState<AgentUsageHours>(initialHours);
	const [state, setState] = useState<AgentUsageLoadState>({ phase: "loading" });

	const profilesSeq = useRef(0);
	const loadSeq = useRef(0);
	const abortRef = useRef<AbortController | null>(null);

	const loadProfiles = useCallback(() => {
		const seq = ++profilesSeq.current;
		setProfilesStatus("loading");
		setState({ phase: "loading" });
		void listProfiles()
			.then((listed) => {
				if (seq !== profilesSeq.current) return;
				setProfiles(listed);
				setSelectedBackendId((current) =>
					defaultBackendId(listed, current ?? initialBackendId),
				);
				setProfilesStatus("ready");
				if (listed.length === 0) {
					setState({ phase: "noBackend" });
				}
			})
			.catch((error: unknown) => {
				if (seq !== profilesSeq.current) return;
				setProfilesStatus("failed");
				setState({
					phase: "failed",
					message: error instanceof Error ? error.message : String(error),
				});
			});
	}, [initialBackendId, listProfiles]);

	useEffect(() => {
		loadProfiles();
		return () => {
			profilesSeq.current += 1;
		};
	}, [loadProfiles]);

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
		if (profilesStatus !== "ready") return;
		if (!selectedBackendId) {
			if (profiles.length === 0) setState({ phase: "noBackend" });
			return;
		}
		load(selectedBackendId, hours);
		return () => {
			loadSeq.current += 1;
			abortRef.current?.abort();
		};
	}, [hours, load, profiles.length, profilesStatus, selectedBackendId]);

	const reload = useCallback(() => {
		if (profilesStatus === "failed") {
			loadProfiles();
			return;
		}
		if (!selectedBackendId) return;
		load(selectedBackendId, hours);
	}, [hours, load, loadProfiles, profilesStatus, selectedBackendId]);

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
