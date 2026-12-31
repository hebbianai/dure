import { useEffect, useState } from "react";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { inspectHmuxSessionExact } from "@/lib/hmux/identity/exactHmuxSessionInspection";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { resolveRemoteHmuxStandaloneController } from "@/lib/hmux/remote/remoteHmuxControllerResolution";
import { type DureBackendProfileSummary, listDureBackendProfiles } from "@/lib/ipc/dureBackendProfiles";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { useStore } from "@/store";
import type { Agent } from "@/types";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";

/** Settings and Work offer saving only where the local app can write it. */
export function useResumeOptions(profileId: string | undefined) {
	// Only the main window watches profiles. A detached window reads the
	// catalog on demand, while showing a resume question or its setting.
	const catalog = useBackendCompatibilityStore(({ profiles }) => profileId ? profiles : undefined);
	const lookup = catalog?.length === 0 ? profileId : undefined;
	const [found, setFound] = useState<DureBackendProfileSummary>();
	useEffect(() => {
		if (!lookup) { setFound(undefined); return; }
		let current = true;
		void listDureBackendProfiles().catch(() => []).then((profiles) => {
			if (current) setFound(profiles.find(({ id }) => id === lookup));
		});
		return () => { current = false; };
	}, [lookup]);
	const profile = lookup && found?.id === lookup ? found : catalog?.find(({ id }) => id === profileId);
	if (!profile?.offersResumeChoice) return "summary";
	return profileId === LOCAL_BACKEND_PROFILE && profile.remembersResumeChoice ? "remember" : "both";
}

/** The backend can update without the Host. An older Host knows only
 * the summary key. A local catalog entry never speaks for an SSH Host. */
export function useResumeMenuOptions(agent: Agent, menuEpoch: string | undefined) {
	const options = useResumeOptions(menuEpoch && managedBackendProfileId(agent));
	const binding = menuEpoch && options !== "summary" && agent.runtimeBinding?.runtime === "hmux_managed_v1"
		? agent.runtimeBinding : undefined;
	const cached = useStore(({ hmuxSessionMetadata }) => {
		if (binding?.source !== "local") return undefined;
		const local = hmuxSessionMetadata[hmuxSessionMetadataKey(binding.workspaceId, binding.sessionId)];
		return local?.terminalEpoch === menuEpoch ? local : undefined;
	});
	const [supported, setSupported] = useState<{ binding: Agent["runtimeBinding"]; epoch: string }>();
	useEffect(() => {
		if (cached || !binding || !menuEpoch) return;
		let current = true;
		const { sessionId, workspaceId } = binding;
		const read = binding.source === "local"
			? inspectHmuxSessionExact({ sessionId, workspaceId })
			: resolveRemoteHmuxStandaloneController(useStore.getState().sshHosts, binding).then(({ session }) => session);
		void read.then((session) => {
			if (current && session?.terminalEpoch === menuEpoch && offersFull(session))
				setSupported({ binding, epoch: menuEpoch });
		}).catch(() => {});
		return () => { current = false; };
	}, [binding, menuEpoch, cached]);
	const full = cached ? offersFull(cached) : binding && supported?.binding === binding && supported.epoch === menuEpoch;
	return full ? options : "summary";
}

function offersFull(session: { sessionClass?: string; capabilities: readonly string[] }) {
	return session.sessionClass === "managed" && session.capabilities.includes("terminal_resume_full_v1");
}
