import { useDureBackendAnsweredSince } from "@/lib/ipc/dureBackendAnswers";
import { providerCheckIncomplete, waitForProviderCheck } from "../../../cli/lib/contracts/launch-provider.mjs";
import { useEffect, useRef, useState } from "react";
import { resolveProjectBackend } from "@/lib/agents/projectBackend";
import { createAgentStartClient } from "@/lib/ipc/dureAgentStart";
import { listDureBackendProfiles, type DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import { autoPermission } from "@/lib/work/newAgentProvider";
import { refusedProviderChoice } from "@/lib/work/providerRefusal";
import type { NewAgentChoices } from "@/lib/work/newAgentDraft";

type Suggestion = Awaited<ReturnType<ReturnType<typeof createAgentStartClient>["suggestProvider"]>>;

/** One question per choice of target and permissions, independent of the
 * draft text. A late answer cannot replace a manual pick or another host. */
export function useProviderSuggestion(
	open: boolean,
	profile: string | undefined,
	choices: NewAgentChoices,
	wantAuto: boolean,
	preparing = false,
	serverProfile?: DureBackendProfileSummary,
) {
	const host = choices.hostId;
	const project = choices.projectId ?? undefined;
	const interaction = choices.interactionPreference;
	const permission = autoPermission(choices.permission);
	const target = open && !choices.cloud && !choices.cloudIfPossible && !choices.reportsTo && profile ? profile : undefined;
	const [answer, setAnswer] = useState<{ key: string; pick?: Suggestion; error?: unknown; wrongRoute?: boolean }>();
	const inFlight = useRef<Promise<void> | undefined>(undefined);
	const [support, setSupport] = useState<{ target: string; supported: boolean; older: boolean; missingSince?: number }>();
	const current = !host && target && support?.target === target ? support : undefined;
	const answered = useDureBackendAnsweredSince(target ?? "", current?.missingSince);
	useEffect(() => {
		if (!target || host) { setSupport(undefined); return; }
		if (current && !answered) return;
		let live = true;
		const since = Date.now();
		void listDureBackendProfiles().then(
			(profiles) => profiles.find((entry) => entry.id === target),
			() => undefined,
		).then((entry) => {
			// A missing catalog at first launch can precede the first backend
			// answer. A known profile without support is already conclusive.
			if (live) setSupport({
				target, supported: !!entry?.protocolSupported && entry.offersProviderChoice === true,
				older: !!entry && entry.offersProviderChoice !== true,
				missingSince: !entry && !answered ? since : undefined,
			});
		});
		return () => { live = false; };
	}, [target, host, current, answered]);
	const supported = host ? !!target && serverProfile?.id === target && serverProfile.protocolSupported &&
		serverProfile.offersProviderChoice === true : !!current?.supported;
	const enabled = supported && wantAuto;
	const [setupRevision, setSetupRevision] = useState(0);
	const paused = useRef<string | undefined>(undefined);
	const key = enabled ? JSON.stringify([host, target, project, permission, interaction, setupRevision]) : undefined;
	useEffect(() => {
		// Send takes over. Its answer, including a refusal, belongs to this
		// intent. Releasing the draft must not start a new round of reads.
		if (preparing) {
			paused.current = key;
			if (key) setAnswer({ key });
			return;
		}
		if (key && paused.current === key) return;
		paused.current = undefined;
		setAnswer(undefined);
		if (!key || !target) return;
		const controller = new AbortController();
		const { signal } = controller;
		// Serialize the reads, but never make another choice wait for a timer.
		const previous = inFlight.current;
		inFlight.current = (async () => {
			await previous;
			if (signal.aborted) return;
			let partial: Suggestion | undefined;
			for (const first of [true, false]) {
				try {
					const route = await resolveProjectBackend(host ? { kind: "ssh", sshHostId: host } : { kind: "local" });
					if (signal.aborted) return;
					if (!route || route.profileId !== target) {
						setAnswer({ key, wrongRoute: true });
						return;
					}
					const pick = await createAgentStartClient().suggestProvider(permission, route, project, interaction);
					if (signal.aborted) return;
					setAnswer({ key, pick });
					if (!first || !pick.notice?.leftOut?.length) return;
					partial = pick;
				} catch (error) {
					if (signal.aborted) return;
					const code = error instanceof Error && "code" in error ? error.code : undefined;
					const waiting = providerCheckIncomplete(code) || code === "backend_request_deadline_exceeded" ||
						code === "backend_transport_queue_timeout" || code === "backend_transport_timeout";
					if (!first || !waiting) {
						setAnswer({ key, error, pick: waiting ? partial : undefined });
						return;
					}
				}
				await waitForProviderCheck(signal).catch(() => {});
				if (signal.aborted) return;
			}
		})();
		return () => controller.abort();
	}, [key, target, host, project, permission, interaction, preparing]);
	const latest = key && answer?.key === key ? answer : undefined;
	const checkingProfile = !!(target && !host && wantAuto && (!current || current.missingSince !== undefined));
	const retryProfile = wantAuto && current && !current.supported && !current.older && !checkingProfile
		? () => setSupport(undefined) : undefined;
	const pending = checkingProfile || (enabled && !latest);
	// An explicit Auto pick cannot silently turn into a direct start when
	// the person moves this draft to an older host.
	const unavailable = open && choices.autoProvider === true && !supported && !pending;
	return {
		supported,
		...(retryProfile ? { retryProfile } : {}),
		...(checkingProfile ? { checkingProfile: true } : {}),
		...(current?.older ? { older: true } : {}),
		afterSetup: () => setSetupRevision((value) => value + 1),
		enabled,
		pending,
		missing: unavailable || !!latest?.wrongRoute || !!refusedProviderChoice(latest?.error),
		pick: latest?.pick,
		error: latest?.error,
	};
}
