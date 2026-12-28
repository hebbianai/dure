import { useCallback, useEffect, useRef, useState } from "react";
import { useInterfaceMode } from "@/components/workspace/useInterfaceMode";
import {
	AGENT_ENDED,
	AGENT_NOT_FOUND,
	scheduleErrorMessage,
} from "@/lib/automations/scheduleContract";
import {
	readScheduleNotes,
	type ScheduleNotes,
} from "@/lib/automations/scheduleNotes";
import {
	DureBackendRequestError,
	dureBackendRefused,
} from "@/lib/ipc/dureBackend";
import { createGraphClient, type GraphSnapshot } from "@/lib/ipc/dureGraph";
import {
	createScheduleClient,
	type ScheduleSnapshot,
} from "@/lib/ipc/dureSchedule";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { agentSpawnInteractionPreference } from "@/lib/workspace/pane/interfaceMode";
import { useStore } from "@/store";

type AutomationCatalog = { snapshot: ScheduleSnapshot } & (
	| { graphs: GraphSnapshot; graphError?: never }
	| { graphs?: never; graphError: string }
);

/** The Default agent pane choice a schedule records when it is saved, read
 * at save time so a setting changed while the editor is open applies. */
export function readScheduleInteractionPreference(): "native_cli" | undefined {
	return agentSpawnInteractionPreference(useStore.getState().uiPrefs);
}

const NO_NOTES: ScheduleNotes = new Map();

export function useAutomations() {
	const [client] = useState(() => createScheduleClient());
	const [graphClient] = useState(() => createGraphClient());
	const [catalog, setCatalog] = useState<AutomationCatalog>();
	const [loading, setLoading] = useState(true);
	const [error, setError] = useState<string>();
	const [revision, refresh] = useState(0);
	const pro = useInterfaceMode() === "pro";
	const [notes, setNotes] = useState<{ snapshot: ScheduleSnapshot; values: ScheduleNotes }>();
	// Changes when a question about a folder came or was answered, which can
	// pause a schedule.
	const questions = useFailedStarts((state) => state.questions);
	useEffect(() => {
		let current = true;
		setLoading(true);
		setError(undefined);
		void client
			.list()
			.then(async (value) => {
				if (!current) return;
				try {
					const graphSnapshot = await graphClient.list(value.authority);
					if (current) setCatalog({ snapshot: value, graphs: graphSnapshot });
				} catch (reason) {
					if (!current) return;
					// A backend without the graph engine (#2837) has no graphs:
					// its Automations are its schedules.
					if (dureBackendRefused(reason, "orchestration_method_unsupported")) {
						setCatalog({
							snapshot: value,
							graphs: { authority: value.authority, workflows: [] },
						});
					} else {
						setCatalog({
							snapshot: value,
							graphError: scheduleErrorMessage(reason),
						});
					}
				}
			})
			.catch((reason: unknown) => {
				if (current) setError(scheduleErrorMessage(reason));
			})
			.finally(() => {
				if (current) setLoading(false);
			});
		return () => {
			current = false;
		};
	}, [client, graphClient, revision, questions]);
	const snapshot = catalog?.snapshot;
	useEffect(() => {
		if (!snapshot) return;
		let current = true;
		void readScheduleNotes(client, snapshot).then((read) => {
			if (current) setNotes({ snapshot, values: read });
		});
		return () => {
			current = false;
		};
	}, [client, snapshot]);
	return {
		client,
		graphClient,
		graphs: catalog?.graphs,
		graphError: catalog?.graphError,
		snapshot,
		notes: notes && notes.snapshot === snapshot ? notes.values : NO_NOTES,
		loading,
		error,
		pro,
		refresh: () => refresh((value) => value + 1),
	};
}

/** The request closure retains its exact payload, revision, and route on an
 * uncertain response. Retrying cannot silently create a second manual run. */
export function useAutomationAction(errorMessage = scheduleErrorMessage) {
	const attempt = useRef<(() => Promise<void>) | undefined>(undefined);
	const inFlight = useRef(false);
	const [busy, setBusy] = useState(false);
	const [retryable, setRetryable] = useState(false);
	const [error, setError] = useState<string>();
	const perform = useCallback(
		async (operation?: () => Promise<void>) => {
			if (inFlight.current) return;
			if (!attempt.current) attempt.current = operation;
			if (!attempt.current) return;
			inFlight.current = true;
			setBusy(true);
			setError(undefined);
			try {
				await attempt.current();
				attempt.current = undefined;
				setRetryable(false);
			} catch (reason) {
				const rejected =
					reason instanceof DureBackendRequestError &&
					(reason.failure.kind === "authority_changed" ||
						(reason.failure.kind === "operation" &&
							reason.failure.disposition === "terminal") ||
						[
							"schedule_request_invalid",
							"schedule_expression_invalid",
							"schedule_timezone_invalid",
							"schedule_project_not_found",
							"schedule_not_found",
							"schedule_revision_conflict",
							"schedule_identity_conflict",
							"schedule_idempotency_conflict",
							// Turned on while its agent can't take a prompt.
							AGENT_ENDED,
							AGENT_NOT_FOUND,
						].includes(reason.code));
				if (rejected) attempt.current = undefined;
				setRetryable(!rejected);
				setError(errorMessage(reason));
			} finally {
				inFlight.current = false;
				setBusy(false);
			}
		},
		[errorMessage],
	);
	return { busy, retryable, error, perform };
}
