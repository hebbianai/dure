import { useDureBackendAnsweredSince } from "@/lib/ipc/dureBackendAnswers";
import { BACKEND_WAIT_MS, backendRequestWait } from "@/lib/ipc/dureBackend";
import { sameDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import { onLocalBackendUp, usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { providerCheckIncomplete } from "../../../cli/lib/contracts/launch-provider.mjs";
import { useEffect, useRef, useState } from "react";
import { resolveProjectBackend } from "@/lib/agents/projectBackend";
import { createAgentStartClient } from "@/lib/ipc/dureAgentStart";
import { listDureBackendProfiles, type DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import { autoPermission } from "@/lib/work/newAgentProvider";
import { refusedProviderChoice } from "@/lib/work/providerRefusal";
import type { NewAgentChoices } from "@/lib/work/newAgentDraft";

type Suggestion = Awaited<ReturnType<ReturnType<typeof createAgentStartClient>["suggestProvider"]>>;

type LevelSuggestion = Awaited<ReturnType<ReturnType<typeof createAgentStartClient>["suggestWorkLevel"]>>;
type Route = NonNullable<Awaited<ReturnType<typeof resolveProjectBackend>>>;

/** Only the read-only preview has this cadence. Send owns its own deadline. */
function waitForPreview(signal: AbortSignal, local: boolean) {
	return new Promise<void>((resolve) => {
		const timer = setTimeout(done, 1000);
		const unsubscribe = local ? onLocalBackendUp(done) : undefined;
		signal.addEventListener("abort", done, { once: true });
		function done() {
			clearTimeout(timer);
			unsubscribe?.();
			signal.removeEventListener("abort", done);
			resolve();
		}
	});
}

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
	const level = choices.workLevel;
	const effort = level ? choices.effort ?? undefined : undefined;
	const target = open && !choices.cloud && !choices.cloudIfPossible && (!choices.reportsTo || level) && profile ? profile : undefined;
	const [answer, setAnswer] = useState<{ key: string; pick?: Suggestion | LevelSuggestion; route?: Route; error?: unknown; wrongRoute?: boolean }>();
	const inFlight = useRef<Promise<void> | undefined>(undefined);
	const [support, setSupport] = useState<{ target: string; entry?: DureBackendProfileSummary; supported: boolean; older: boolean; missingSince?: number }>();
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
				target, entry, supported: !!entry?.protocolSupported && entry.offersProviderChoice === true,
				older: !!entry && entry.offersProviderChoice !== true,
				missingSince: !entry && !answered ? since : undefined,
			});
		});
		return () => { live = false; };
	}, [target, host, current, answered]);
	const supported = host ? !!target && serverProfile?.id === target && serverProfile.protocolSupported &&
		serverProfile.offersProviderChoice === true : !!current?.supported;
	const entry = host ? serverProfile : current?.entry;
	const levels = supported && entry?.offersWorkLevelChoice === true;
	const queuedLevels = levels && entry?.offersQueuedWorkLevelChoice === true;
	const enabled = supported && wantAuto && (!level || levels);
	const [setupRevision, setSetupRevision] = useState(0);
	const paused = useRef<string | undefined>(undefined);
	const key = enabled ? JSON.stringify([host, target, project, permission, interaction, setupRevision, level, effort]) : undefined;
	useEffect(() => {
		// Send takes over. Its answer, including a refusal, belongs to this
		// intent. Releasing the draft must not start a new round of reads.
		if (preparing) {
			paused.current = key;
			if (key) setAnswer((previous) => level && previous?.key === key ? previous : { key });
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
			let partialOn: Route | undefined;
			let silentSince = Date.now();
			while (!signal.aborted) {
				let askedOn: Route | undefined;
				try {
					const route = await resolveProjectBackend(host ? { kind: "ssh", sshHostId: host } : { kind: "local" });
					if (signal.aborted) return;
					if (!route || route.profileId !== target) {
						setAnswer({ key, wrongRoute: true });
						return;
					}
					if (partialOn && !sameDureBackendRouteAuthority(partialOn, route)) {
						setAnswer({ key, wrongRoute: true });
						return;
					}
					askedOn = route;
					const client = createAgentStartClient();
					const pick = level
						? await client.suggestWorkLevel({
							workLevel: level, effort, projectId: project, permissionOverride: permission, interactionPreference: interaction,
						}, route)
						: await client.suggestProvider(permission, route, project, interaction);
					if (signal.aborted) return;
					setAnswer({ key, pick, route });
					if (partialOn || !pick.notice?.leftOut?.length) return;
					partialOn = route;
				} catch (error) {
					if (signal.aborted) return;
					const code = error instanceof Error && "code" in error ? error.code : undefined;
					const checking = providerCheckIncomplete(code);
					const wait = backendRequestWait(code);
					const { start, updatingData } = usePreviousBackendStore.getState().shown;
					const startup = !host && (start === "starting" || updatingData) && wait === "unreachable";
					// A partial result is usable now. One follow-up can improve it,
					// but repeated checking or silence must not replace it with an error.
					if (partialOn && (checking || wait)) return;
					// An explicit checking response proves the host is answering.
					// An unanswered transport gets only the normal Work wait window.
					if (checking) silentSince = Date.now();
					else if ((!startup && wait !== "waiting") || Date.now() - silentSince >= BACKEND_WAIT_MS) {
						setAnswer({ route: askedOn, key, error });
						return;
					}
				}
				await waitForPreview(signal, !host);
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
	const unavailable = open && choices.autoProvider === true && (!supported || (!!level && !levels)) && !pending;
	return {
		supported, levels, queuedLevels,
		route: latest?.route,
		levelPick: latest?.pick && "levelRevision" in latest.pick ? latest.pick : undefined,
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
