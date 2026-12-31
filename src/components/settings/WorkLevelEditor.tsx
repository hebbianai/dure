import { useEffect, useLayoutEffect, useMemo, useState } from "react";
import { useLaunchCatalogSignIn } from "@/components/agents/useLaunchCatalogSignIn";
import { expectedProviders, useLaunchCatalogs } from "@/components/agents/useLaunchCatalogs";
import { backendProfileDisplayName } from "@/lib/agents/accountRecoveryOverview";
import { launchCatalogGroups, type LaunchCatalog } from "@/lib/agents/launchCatalogs";
import type { WorkLevel } from "@/lib/agents/launchMenu";
import { t } from "@/lib/i18n";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { listDureBackendProfiles, type DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import { createWorkLevelsClient, type WorkLevelsSnapshot, workLevelStorageAvailable } from "@/lib/ipc/dureWorkLevels";
import { showErrorToast } from "@/lib/toast";
import { agentSpawnInteractionPreference } from "@/lib/agents/agentSpawnInteractionPreference";
import { useGeneralPageState } from "./useGeneralPageState";
import { useSshHostsSectionState } from "./useSshHostsSectionState";
import { PROVIDERS } from "@/types";
import { WorkLevelSettings } from "./WorkLevelSettings";

export function WorkLevelEditor() {
	const [profiles, setProfiles] = useState<DureBackendProfileSummary[]>([]);
	const [selected, select] = useState<string>();
	useEffect(() => {
		let active = true;
		void listDureBackendProfiles().then((list) => {
			if (active) setProfiles(list.filter(workLevelStorageAvailable));
		}).catch(() => {});
		return () => { active = false; };
	}, []);
	const profile = selected ? profiles.find((p) => p.id === selected) :
		profiles.find((p) => p.kind === "local") ?? profiles.find((p) => p.default) ?? profiles[0];
	return profile ? <ComputerLists profiles={profiles} profile={profile} select={select} /> : null;
}

function catalogFor(level: WorkLevel, entries: LaunchCatalog[], terminal: boolean, signIn: (entry: LaunchCatalog) => (() => void) | undefined) {
	return expectedProviders.flatMap((id) => {
		const rows = entries.filter((entry) => entry.provider === id);
		const available = rows.filter((row) => row.catalog);
		const sources = available.length ? available : rows.slice(0, 1);
		if (!sources.length) return [{ providerId: id, label: PROVIDERS[id].label, models: [] }];
		const groups = sources.flatMap((entry) => launchCatalogGroups(entry, level, Date.now(), terminal, signIn(entry)));
		const models = groups.flatMap((group) => group.models);
		return [{ ...groups[0], models: models.filter((model, i) => models.findIndex((m) => m.value === model.value) === i) }];
	});
}

function ComputerLists({ profiles, profile, select }: {
	profiles: DureBackendProfileSummary[];
	profile: DureBackendProfileSummary;
	select(id: string): void;
}) {
	const { sshHosts: hosts } = useSshHostsSectionState();
	const terminal = !!agentSpawnInteractionPreference(useGeneralPageState().ui);
	const [loaded, setLoaded] = useState<{ document: WorkLevelsSnapshot; target: WorkLevelsSnapshot["routeAuthority"] }>();
	const [failed, setFailed] = useState<string>();
	const [writing, setWriting] = useState(false);
	const [retry, refresh] = useState(0);
	const [reload, reread] = useState(0);
	const client = useMemo(() => createWorkLevelsClient(), []);
	useEffect(() => {
		let active = true;
		setLoaded(undefined);
		setFailed(undefined);
		setWriting(false);
		void resolveSelectedDureBackendRouteAuthority(profile.id).then(async (route) => {
			if (!active) return;
			const document = await client.read(profile, route);
			if (active && document) setLoaded({ document, target: document.routeAuthority });
		}).catch(() => { if (active) setFailed(profile.id); });
		return () => { active = false; client.close(); };
	}, [client, profile, reload]);
	const target = loaded?.target.profileId === profile.id ? loaded.target : undefined;
	const snapshot = target && loaded?.document;
	const entries = useLaunchCatalogs(target, retry);
	const name = backendProfileDisplayName(profile, hosts, t("common.backend.thisComputer"));
	const { action, dialog } = useLaunchCatalogSignIn(entries, name, () => refresh((n) => n + 1));
	const catalog = useMemo(() => ({
		hard: catalogFor("hard", entries, terminal, action),
		medium: catalogFor("medium", entries, terminal, action),
		easy: catalogFor("easy", entries, terminal, action),
	}), [entries, terminal, action]);
	const [answer, setAnswer] = useState<{
		entries: LaunchCatalog[]; document: WorkLevelsSnapshot;
		result: NonNullable<ReturnType<typeof client.suggestions>>;
	}>();
	// Refresh the client's exact first-edit result before another interaction.
	// A later catalog must leave the menu of a saved choice mounted.
	useLayoutEffect(() => {
		if (!snapshot || (answer?.document === snapshot && answer.entries === entries)) return;
		const result = client.suggestions(snapshot, entries.map((item) => item.read), expectedProviders);
		if (result) setAnswer({ entries, document: snapshot, result });
	}, [entries, snapshot, client, answer]);
	const suggestionResult = answer && answer.document === snapshot ? answer.result : undefined;
	return <><WorkLevelSettings
		profiles={profiles} backendId={profile.id} onBackendChange={select}
		profileLabel={(p) => backendProfileDisplayName(profiles.find((entry) => entry.id === p.id) ?? p, hosts, t("common.backend.thisComputer"))}
		failedProfileId={failed} disabled={writing} routeAuthority={snapshot?.routeAuthority}
		view={snapshot && suggestionResult && { ...snapshot, suggestionResult, catalog }}
		onRetry={() => refresh((n) => n + 1)}
		onChange={async (authority, revision, level, change, accepted) => {
			if (!target || !snapshot || snapshot.routeAuthority !== authority || snapshot.revision !== revision || writing) return;
			setWriting(true);
			try {
				const reply = await client.edit(snapshot, level, change, accepted === suggestionResult ? suggestionResult : undefined);
				if (!reply) return;
				// An exact-route write returns a new document, not a new login observation.
				// Keep the consent for the unchanged set of missing services on this visit.
				if (answer && !reply.conflict) setAnswer({ ...answer, document: reply.snapshot });
				setLoaded({ document: reply.snapshot, target });
				if (reply.conflict) showErrorToast(t("common.saveFailed", { error: t("common.conflict") }));
			} catch {
				showErrorToast(t("common.saveFailed", { error: t("settings.agents.offline", {
					computer: backendProfileDisplayName(profile, hosts, t("common.backend.thisComputer")),
				}) }));
				reread((n) => n + 1);
			} finally {
				setWriting(false);
			}
		}}
	/>{dialog}</>;
}
