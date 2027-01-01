import { useDureBackendAnsweredSince } from "@/lib/ipc/dureBackendAnswers";
import { sameDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import { readProviderPreview } from "@/lib/work/providerPreview";
import { useEffect, useRef, useState } from "react";
import { resolveProjectBackend } from "@/lib/agents/projectBackend";
import { createAgentStartClient } from "@/lib/ipc/dureAgentStart";
import { listDureBackendProfiles, type DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import { autoPermission } from "@/lib/work/newAgentProvider";
import { refusedProviderChoice } from "@/lib/work/providerRefusal";
import { type NewAgentChoices, workLevelPins } from "@/lib/work/newAgentDraft";

type Suggestion = Awaited<ReturnType<ReturnType<typeof createAgentStartClient>["suggestProvider"]>>;

type LevelSuggestion = Awaited<ReturnType<ReturnType<typeof createAgentStartClient>["suggestWorkLevel"]>>;
type Route = NonNullable<Awaited<ReturnType<typeof resolveProjectBackend>>>;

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
	// A restored attempt can still carry the old list revision. Only the
	// person's explicit pins belong to the next read.
	const level = workLevelPins(choices.workLevel);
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
	const [previewRevision, setPreviewRevision] = useState(0);
	const paused = useRef<string | undefined>(undefined);
	const key = enabled ? JSON.stringify([host, target, project, permission, interaction, previewRevision, level, effort]) : undefined;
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
			let askedOn: Route | undefined;
			await readProviderPreview(signal, !host, async () => {
				askedOn = undefined;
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
				if (pick.notice?.leftOut?.length) {
					partialOn = route;
					return "partial";
				}
			}, (error) => setAnswer({ route: askedOn, key, error }));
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
		refreshPreview: () => setPreviewRevision((value) => value + 1),
		enabled,
		pending,
		missing: unavailable || !!latest?.wrongRoute || !!refusedProviderChoice(latest?.error),
		pick: latest?.pick,
		error: latest?.error,
	};
}
