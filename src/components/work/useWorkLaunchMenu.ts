import { useEffect, useState } from "react";
import { useLaunchCatalogs } from "@/components/agents/useLaunchCatalogs";
import { type LaunchField, type WorkLevel, workLevels } from "@/lib/agents/launchMenu";
import { effortLabel } from "@/lib/agents/providerModels";
import { resolveProjectBackend } from "@/lib/agents/projectBackend";
import { t } from "@/lib/i18n";
import { createAgentStartClient } from "@/lib/ipc/dureAgentStart";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { autoPermission } from "@/lib/work/newAgentProvider";
import { readProviderPreview } from "@/lib/work/providerPreview";
import { refusedProviderChoice } from "@/lib/work/providerRefusal";
import type { useWorkNew } from "./useWorkNew";

type Preview = Awaited<ReturnType<ReturnType<typeof createAgentStartClient>["suggestWorkLevel"]>>;
type Answer = { pick: Preview } | { error: unknown };

/** The three preview rows belong to this visit and this exact computer. The
 * chosen kind gets its own fresh answer before Send can use its revision. */
export function useWorkLaunchMenu(state: ReturnType<typeof useWorkNew>) {
	const { choices, auto, profile } = state;
	const { hostId, projectId, interactionPreference, permission } = choices;
	const [field, setField] = useState<LaunchField>();
	const [visit, setVisit] = useState(0);
	const route = auto?.route;
	const scope = auto?.levels && profile ? JSON.stringify([profile, hostId, projectId, interactionPreference, route, visit]) : undefined;
	const key = scope && JSON.stringify([scope, permission]);
	const [target, setTarget] = useState<{ key: string; authority: DureBackendRouteAuthorityV1 }>();
	const authority = scope && target?.key === scope ? target.authority : undefined;
	const discover = field === "work" || field === "model" || field === "effort";
	useEffect(() => {
		if (!scope || !discover) return;
		if (route && route.profileId === profile) {
			setTarget({ key: scope, authority: route });
			return;
		}
		let live = true;
		void resolveProjectBackend(hostId ? { kind: "ssh", sshHostId: hostId } : { kind: "local" }).then((resolved) => {
			if (live && resolved && resolved.profileId === profile) setTarget({ key: scope, authority: resolved });
		}).catch(() => {});
		return () => { live = false; };
	}, [hostId, scope, profile, discover, route]);
	const entries = useLaunchCatalogs(authority, 0);
	return {
		entries, key, authority, onFieldOpen: setField,
		close() { setField(undefined); setVisit((n) => n + 1); },
	};
}

/** Mount only inside the work submenu, so Back also cancels pending reads. */
export function useWorkLevelPreviews(
	{ key, authority, entries }: ReturnType<typeof useWorkLaunchMenu>,
	{ permission, projectId, interactionPreference }: ReturnType<typeof useWorkNew>["choices"],
) {
	const [answers, setAnswers] = useState<{ key: string; levels: Partial<Record<WorkLevel, Answer>> }>();
	useEffect(() => {
		if (!key || !authority) return;
		const controller = new AbortController();
		const { signal } = controller;
		const levels: Partial<Record<WorkLevel, Answer>> = {};
		const client = createAgentStartClient();
		for (const kind of workLevels) {
			const show = (answer: Answer) => {
				if (signal.aborted) return;
				levels[kind] = answer;
				setAnswers({ key, levels: { ...levels } });
			};
			void readProviderPreview(signal, authority.target.source === "local", async () => {
				const pick = await client.suggestWorkLevel({
					workLevel: { kind }, permissionOverride: autoPermission(permission), projectId: projectId ?? undefined, interactionPreference,
				}, authority);
				show({ pick });
				return undefined;
			}, (error) => show({ error }));
		}
		return () => controller.abort();
	}, [key, authority, permission, projectId, interactionPreference]);
	function preview(kind: WorkLevel) {
		const answer = key && answers?.key === key ? answers.levels[kind] : undefined;
		if (!answer) return { label: t("common.checking") };
		if ("error" in answer) {
			const refusal = refusedProviderChoice(answer.error);
			return refusal ? { refusal } : { label: t("work.launch.cannotStart") };
		}
		const { provider, model, effort } = answer.pick;
		const label = entries.find((e) => e.provider === provider && e.catalog?.models.some((m) => m.value === model))
			?.catalog?.models.find((m) => m.value === model)?.displayName;
		return { label: [label ?? model, effort && effortLabel(effort)].filter(Boolean).join(" ") };
	}
	return { hard: preview("hard"), medium: preview("medium"), easy: preview("easy") };
}
