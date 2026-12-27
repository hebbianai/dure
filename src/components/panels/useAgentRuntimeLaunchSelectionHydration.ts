import { useCallback, useEffect, useMemo, useState } from "react";
import type { StructuredAgentRuntimeProjectionSourceV1 } from "@/lib/agents/agentRuntimeProjectionRecovery";
import type {
	RecoveredStructuredAgentRuntimeProjection,
	StructuredAgentRuntimeProjectionRecoveryRequestV1,
} from "@/lib/agents/agentRuntimeStructuredProjectionRecovery";
import { readTerminalLaunchPresentation } from "@/lib/agents/terminalLaunchPresentation";
import type { DureProviderPermissionModeV1 } from "@/lib/ipc/dureAgentRuntime";
import { useBackendStart, useReadAtBackendStart } from "@/lib/platform/previousBackend";
import { useStore } from "@/store";
import type { Agent } from "@/types";

export interface AgentRuntimeLaunchState {
	loaded: boolean;
	hydrationError: boolean;
	model: string | null;
	effort: string | null;
	permissionMode: DureProviderPermissionModeV1;
	ownerKey: string | null;
	selectionRevision: number;
}

interface AgentRuntimeLaunchSelectionHydrationOptions {
	agentId: string;
	ownerKey: string | null;
	backendProfileId?: string;
	interactionSessionId?: string;
	/** The backend a terminal Agent's settings are read from where this
	 * window has none yet; without it they are not read. */
	terminalBackendProfileId?: string;
	getAgent: () => Agent | undefined;
	isCurrentSource: (
		agentId: string,
		backendProfileId: string,
		interactionSessionId: string,
	) => boolean;
	recoverRuntimeProjection: (
		source: StructuredAgentRuntimeProjectionSourceV1,
		request: StructuredAgentRuntimeProjectionRecoveryRequestV1,
	) => Promise<RecoveredStructuredAgentRuntimeProjection | undefined>;
}

const initialLaunchState: AgentRuntimeLaunchState = {
	loaded: false,
	hydrationError: false,
	model: null,
	effort: null,
	permissionMode: "default",
	ownerKey: null,
	selectionRevision: -1,
};

export function useAgentRuntimeLaunchSelectionHydration({
	agentId,
	ownerKey,
	backendProfileId,
	interactionSessionId,
	terminalBackendProfileId,
	getAgent,
	isCurrentSource,
	recoverRuntimeProjection,
}: AgentRuntimeLaunchSelectionHydrationOptions) {
	const [storedLaunchState, setLaunchState] =
		useState<AgentRuntimeLaunchState>(initialLaunchState);
	const [hydrationAttempt, setHydrationAttempt] = useState(0);
	const committedPresentation = useStore(
		(state) => state.agentRuntimeLaunchPresentation[agentId],
	);
	const projectedLaunchState = useMemo<
		AgentRuntimeLaunchState | undefined
	>(() => {
		if (committedPresentation?.ownerKey !== ownerKey) return undefined;
		return {
			loaded: true,
			hydrationError: false,
			...committedPresentation.launchSelection,
			ownerKey,
			selectionRevision: committedPresentation.selectionRevision,
		};
	}, [committedPresentation, ownerKey]);

	useEffect(() => {
		if (projectedLaunchState) {
			setLaunchState((state) =>
				state.ownerKey === ownerKey &&
				state.selectionRevision >= projectedLaunchState.selectionRevision
					? state
					: projectedLaunchState,
			);
		}
		if (!backendProfileId || !interactionSessionId) {
			setLaunchState((state) =>
				state.ownerKey === ownerKey
					? state
					: { ...initialLaunchState, ownerKey },
			);
		}
	}, [backendProfileId, interactionSessionId, ownerKey, projectedLaunchState]);

	useEffect(() => {
		if (!backendProfileId || !interactionSessionId) return;
		let current = true;
		const recovery = new AbortController();
		const launchBoundary =
			useStore.getState().agentRuntimeLaunchPresentation[agentId];
		setLaunchState((state) =>
			state.ownerKey === ownerKey
				? { ...state, hydrationError: false }
				: {
						...state,
						loaded: false,
						hydrationError: false,
						ownerKey,
					},
		);
		void recoverRuntimeProjection(
			{
				agentId,
				backendProfileId,
				interactionSessionId,
			},
			{ kind: "initial_attach", signal: recovery.signal },
		)
			.then((projection) => {
				if (
					!current ||
					!isCurrentSource(agentId, backendProfileId, interactionSessionId)
				) {
					return;
				}
				if (!projection) {
					setLaunchState((state) =>
						state.ownerKey === ownerKey && !state.hydrationError
							? state
							: { ...state, hydrationError: false, ownerKey },
					);
					return;
				}
				setLaunchState((state) =>
					state.loaded &&
					state.ownerKey === projection.ownerKey &&
					state.selectionRevision >= projection.selectionRevision
						? state
						: {
								loaded: true,
								hydrationError: false,
								...projection.launchSelection,
								ownerKey: projection.ownerKey,
								selectionRevision: projection.selectionRevision,
							},
				);
			})
			.catch(() => {
				if (
					!current ||
					!isCurrentSource(agentId, backendProfileId, interactionSessionId) ||
					useStore.getState().agentRuntimeLaunchPresentation[agentId] !==
						launchBoundary
				) {
					return;
				}
				setLaunchState((state) =>
					state.ownerKey === ownerKey
						? { ...state, hydrationError: true }
						: {
								...initialLaunchState,
								hydrationError: true,
								ownerKey,
							},
				);
			});
		return () => {
			current = false;
			recovery.abort();
		};
	}, [
		agentId,
		backendProfileId,
		hydrationAttempt,
		interactionSessionId,
		isCurrentSource,
		ownerKey,
		recoverRuntimeProjection,
	]);

	// Read once for each runtime: the settings another computer's Agent with
	// the same ID takes the place of here stay known.
	const known =
		projectedLaunchState !== undefined ||
		(storedLaunchState.loaded && storedLaunchState.ownerKey === ownerKey);
	const terminalSource = known ? undefined : terminalBackendProfileId;
	useEffect(() => {
		if (terminalSource === undefined) return;
		let current = true;
		const settle = (hydrationError: boolean) =>
			setLaunchState((state) =>
				state.ownerKey === ownerKey
					? state.hydrationError === hydrationError
						? state
						: { ...state, hydrationError }
					: { ...initialLaunchState, hydrationError, ownerKey },
			);
		settle(false);
		void readTerminalLaunchPresentation(
			{ agentId, backendProfileId: terminalSource },
			getAgent,
			() => current,
		).catch(() => {
			if (current) settle(true);
		});
		return () => {
			current = false;
		};
	}, [agentId, getAgent, hydrationAttempt, ownerKey, terminalSource]);

	const retryHydration = useCallback(
		() => setHydrationAttempt((attempt) => attempt + 1),
		[],
	);

	const launchState = projectedLaunchState
		? storedLaunchState.ownerKey === ownerKey &&
			storedLaunchState.selectionRevision >=
				projectedLaunchState.selectionRevision
			? storedLaunchState
			: projectedLaunchState
		: storedLaunchState.ownerKey === ownerKey
			? storedLaunchState
			: { ...initialLaunchState, ownerKey };
	const readFrom = backendProfileId ?? terminalBackendProfileId;
	const starting = useReadAtBackendStart(
		readFrom,
		launchState.hydrationError,
		retryHydration,
	);
	const start = useBackendStart(readFrom);
	return {
		/** Nothing is known, and the backend that knows isn't up. */
		unread: !launchState.loaded && (start === "starting" || start === "failed"),
		launchState:
			starting && launchState.hydrationError
				? { ...launchState, hydrationError: false }
				: launchState,
		setLaunchState,
		retryHydration,
	};
}
