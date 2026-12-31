// Catalog, saved choices and preview readings for browser review. No launch,
// provider login or application settings are read or written.
import { Plus } from "lucide-react";
import { useMemo, useState } from "react";
import { createRoot } from "react-dom/client";
import { AgentLaunchMenu } from "@/components/agents/AgentLaunchMenu";
import { LaunchEffortOptions, LaunchModelList, LaunchOption, LaunchPermissionOptions, LaunchWorkOptions } from "@/components/agents/LaunchMenuOptions";
import { ChatComposerSendButton, ChatComposerShell } from "@/components/agents/chat/ChatComposerShell";
import { WorkLevelSettings } from "@/components/settings/WorkLevelSettings";
import { WorkProviderRefusal } from "@/components/work/WorkProviderRefusal";
import { Button } from "@/components/ui/button";
import { selectedGroupUsage, type LaunchChoice, splitQuotaGroups, workLabel } from "@/lib/agents/launchMenu";
import { effortLabel } from "@/lib/agents/providerModels";
import { permissionModeLabel } from "@/lib/agents/providerPermissions";
import type { WorkCatalogGroup, WorkLists, WorkSuggestionResult } from "@/lib/agents/workLevelChoices";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import type { ProviderRefusalView } from "@/lib/work/providerRefusal";
import { testDureBackendProfile, testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import "@/index.css";

const params = new URLSearchParams(location.search);
const scene = params.get("scene") ?? "hard";
const lang = scene.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
document.documentElement.classList.toggle("dark", matchMedia("(prefers-color-scheme: dark)").matches);
const state = scene.replace(/-ko$/, "");
const efforts = ["low", "medium", "high", "xhigh", "max"];
const auto = { kind: "auto", low: "high", high: "xhigh" } as const;
const fixed = (value: string) => ({ kind: "fixed", value });
const services = [
	["North", "Cedar 5.2", "Aspen 5.6", "Pine 5.6", "Maple 4.2", "Elm 2.4"],
	["East", "Silver 6.3 Compass", "Copper 6.2"],
	["South", "River 4 Stone", "River 4 Rain", "Wind 3.5", "Sea 5"],
	["West", "Peak 4.7"],
];
const previewEfforts = [
	["xhigh", "xhigh", "medium", "medium", "medium"],
	["xhigh", "medium"],
	["xhigh", "medium", "medium", "medium"],
	["high"],
];
const readings = [
	{ accountName: "Home", leftPercent: 43 },
	{ accountName: "Work", leftPercent: 88 },
	{ accountName: "Home", leftPercent: 64 },
	{ accountName: "Home", leftPercent: 71 },
];
const groups: WorkCatalogGroup[] = services.map(([label, ...models], index) => ({
	label, providerId: label.toLowerCase(), usage: readings[index],
	models: models.map((name, position) => ({
		value: name.toLowerCase().replaceAll(" ", "-"), label: name, efforts, auto,
		effort: effortLabel(previewEfforts[index][position]),
	})),
}));
const entry = (i: number, j: number, effort: { kind: string; [key: string]: unknown }) => ({
	providerId: groups[i].providerId, model: groups[i].models[j].value, effort,
});
const suggested = {
	hard: [entry(0, 0, fixed("xhigh")), entry(1, 0, fixed("xhigh"))],
	medium: [entry(0, 1, auto), entry(1, 0, { ...auto, low: "medium", high: "high" }), entry(2, 0, auto), entry(3, 0, fixed("high"))],
	easy: [entry(0, 2, fixed("medium")), entry(1, 1, fixed("medium")), entry(2, 1, fixed("medium")), entry(3, 0, fixed("medium"))],
} as WorkLists;
const missing = { providerId: "harbor", model: "cloud-3", effort: fixed("high"), detail: { flags: [1] } };
const savedLevels: WorkLists = state === "unavailable" ? {
	medium: [
		...suggested.medium!.slice(0, 1),
		missing,
		{ providerId: "north", model: "ash-2", effort: fixed("max") },
		entry(1, 1, fixed("extended")),
		entry(2, 1, { kind: "adaptive", curve: [1, 3] }),
	],
} : {};
const saved = {
	schemaVersion: 1 as const, revision: 4,
	levelRevisions: { hard: 0, medium: savedLevels.medium ? 3 : 0, easy: 4 },
	levels: savedLevels,
};
const automatic = t("settings.general.defaultProvider.auto");
const hard = groups[state === "overrides" ? 0 : 1].models[0].label;
const everyday = scene.startsWith("quota") ? groups[2].models[0].label : groups[0].models[1].label;
const easy = groups[0].models[2].label;

const extra = effortLabel("xhigh");
const oneService = state === "old-version" || state === "signed-out";
const mixed = state === "mixed" || state === "settings-mixed";
const running = state === "running" || oneService;
const hand = state === "overrides";
const initial: LaunchChoice = state === "auto" ? "auto" : state === "named" || running || mixed ? null : state === "medium" || state === "quota" ? "medium" : "hard";
const full = { accountName: "Home", fullUntilMs: Date.now() + 3600000 };
const refusedHard: ProviderRefusalView | undefined = state === "missing-model" ? { logins: [], services: [] }
	: state === "limit" || state === "refusal" ? {
		logins: [{
			providerId: "East", accountName: full.accountName, executionProfile: { kind: "provider_default" },
			reason: "limit", limit: { window: "weekly", resetsAtMs: full.fullUntilMs },
		}],
		services: state === "limit" ? [] : [
			{ providerId: "West", reason: "unconfirmed" }, { providerId: "North", reason: "not_listed" },
		],
		nextRoomAtMs: full.fullUntilMs,
	} : undefined;
const permissions = (["default", "skip_permissions"] as const).map((value) => ({ value, label: permissionModeLabel(value) }));
const servicesByGroup = groups.flatMap((group) => group.providerId !== "south" ? [group] : splitQuotaGroups(group, [
	{ quotaGroup: "River models", usage: state === "river-full" ? full : readings[2] },
	{ quotaGroup: "Wind and Sea models", usage: state === "river-full" ? { accountName: "Home", leftPercent: 19 } : full },
]));

const computers = [
	testDureBackendProfile("local", "local"),
	testDureBackendProfile("studio", "ssh"),
	testDureBackendProfile("field", "ssh"),
].map((profile) => ({ ...profile, storesWorkLevels: true } as const));
const computerNames: Record<string, string> = { local: t("common.backend.thisComputer"), studio: "Studio", field: "Field" };
const serverChoices: WorkLists = {
	hard: [entry(1, 0, fixed("xhigh"))],
	medium: [entry(3, 0, fixed("high"))],
	easy: [entry(1, 1, fixed("medium"))],
};

// The shared login check supplies these results. West has models on both
// computers, but only the local login is confirmed. The server can still
// offer its models for a manual choice.
const incomplete = ["settings-waiting", "settings-unconfirmed", "settings-failed", "settings-both"].includes(state);
const ready = { complete: true, pending: [], failed: [], unconfirmed: [] };

function serverSuggestions(retried: boolean) {
	const waiting = state === "settings-waiting";
	const unconfirmed = state === "settings-unconfirmed" || state === "settings-both";
	const failed = !retried && (state === "settings-failed" || state === "settings-both");
	return {
		complete: !waiting && !failed && !unconfirmed,
		pending: waiting ? ["north"] : [],
		unconfirmed: unconfirmed ? ["west"] : [],
		failed: failed ? ["north"] : [],
		suggestions: {
			hard: serverChoices.hard,
			medium: [entry(1, 0, auto), ...(retried ? [entry(0, 1, auto)] : [])],
			easy: serverChoices.easy,
		},
	};
}

function SettingsFixture({ catalog }: { catalog: WorkCatalogGroup[] }) {
	const multi = incomplete || ["settings-server", "settings-switch", "settings-offline"].includes(state);
	const [retried, setRetried] = useState(false);
	const [backendId, select] = useState(incomplete || state === "settings-server" ? "studio" : state === "settings-offline" ? "field" : "local");
	const [documents, setDocuments] = useState<Record<string, typeof saved>>({
		local: saved,
		studio: incomplete ? {
			...saved, levelRevisions: { hard: 4, medium: 0, easy: 3 },
			levels: { hard: [entry(1, 0, fixed("high")), missing], easy: [] },
		} : { ...saved, levelRevisions: { hard: 4, medium: 2, easy: 0 }, levels: { medium: [
			...serverChoices.medium!,
			missing,
			entry(1, 1, { kind: "adaptive", curve: [1, 3] }),
		] } },
	});
	// Keep the old reply on screen input during a switch so the view has to reject it.
	const source = state === "settings-switch" ? "local" : backendId;
	const data = documents[source];
	const target = testDureBackendRouteAuthority(backendId, "1", backendId);
	const studio = source === "studio";
	const checks = useMemo<WorkSuggestionResult>(() => studio && incomplete ? serverSuggestions(retried) : {
		...ready,
		suggestions: studio ? serverChoices : mixed ? {
			hard: [suggested.hard![0]],
			medium: [suggested.medium![0], suggested.medium![2]],
			easy: [suggested.easy![0], suggested.easy![2]],
		} : suggested,
	}, [studio, retried]);
	const studioProviders = incomplete
		? ["east", ...checks.unconfirmed, ...checks.pending, ...checks.failed, ...(retried ? ["north"] : [])]
		: ["east", "west"];
	const available = !studio ? catalog : catalog
		.filter(({ providerId }) => studioProviders.includes(providerId))
		.map((group) => {
			if (checks.unconfirmed.includes(group.providerId)) return { ...group, usage: undefined };
			if (checks.pending.includes(group.providerId) || checks.failed.includes(group.providerId)) {
				return { ...group, usage: undefined, models: [] };
			}
			return group;
		});
	return (
		<main className="mx-auto max-w-full pt-8" style={{ width: Number(params.get("column")) || 680 }}>
			<WorkLevelSettings
				profiles={multi ? computers : computers.slice(0, 1)}
				profileLabel={(profile) => computerNames[profile.id]}
				backendId={backendId}
				onBackendChange={select}
				onRetry={() => setRetried(true)}
				routeAuthority={target}
				failedProfileId={backendId === "field" ? backendId : undefined}
				view={data && {
					...data,
					suggestionResult: checks,
					routeAuthority: testDureBackendRouteAuthority(source, "1", source),
					catalog: { hard: available, medium: available, easy: available },
				}}
				onChange={({ profileId }, expectedRevision, level, change, accepted) => setDocuments((previous) => {
					const current = previous[profileId];
					if (current.revision !== expectedRevision) return previous;
					if (current.levels[level] === undefined && (checks.pending.length || (!checks.complete && accepted !== checks))) return previous;
					const revision = expectedRevision + 1;
					const levels = { ...current.levels };
					if (change.kind === "reset") delete levels[level];
					else levels[level] = change.choices;
					const levelRevisions = { ...current.levelRevisions, [level]: revision };
					return { ...previous, [profileId]: { ...current, revision, levels, levelRevisions } };
				})}
			/>
		</main>
	);
}

function Fixture() {
	const [choice, choose] = useState(initial);
	const [named, setNamed] = useState(everyday);
	const [manual, setManual] = useState<{ providerId: string; model: string }>();
	const [signedIn, setSignedIn] = useState(false);
	const catalog: WorkCatalogGroup[] = (running ? servicesByGroup.slice(0, 1) : servicesByGroup).map((group) => {
		if (refusedHard?.logins?.length && group.providerId === "east") return { ...group, usage: full };
		if (state === "old-version" || (mixed && group.providerId === "west")) {
			return {
				...group,
				models: state === "settings-mixed" ? group.models : [],
				catalogIssue: { failure: "version_unsupported", allowCustomModel: true },
			};
		}
		if (!signedIn && (state === "signed-out" || (mixed && group.providerId === "east"))) {
			return { ...group, usage: undefined, models: [], catalogIssue: { failure: "not_signed_in", onSignIn: () => setSignedIn(true) } };
		}
		return group;
	});
	const [effort, setEffort] = useState<string | null>(hand || running ? "high" : null);
	const [permission, setPermission] = useState<"default" | "skip_permissions">(running ? "skip_permissions" : "default");
	if (state.startsWith("settings") || state === "unavailable") return <SettingsFixture catalog={catalog} />;
	const selected = choice === "auto" ? hard : choice === "hard" ? hard : choice === "medium" ? everyday : choice === "easy" ? easy : named;
	const model = !choice && manual ? { ...manual, previewEffort: undefined } : groups.flatMap((group, i) => group.models.map((m, j) => ({
		providerId: group.providerId, model: m.value, label: m.label, previewEffort: previewEfforts[i][j],
	}))).find((m) => m.label === selected)!;
	const level = effort ?? model.previewEffort;
	const refusal = choice === "hard" ? refusedHard : undefined;
	const missingModel = !!refusal && state === "missing-model";
	const currentEffort = !missingModel && level ? effortLabel(level) : undefined;
	const account = missingModel ? undefined : selectedGroupUsage(catalog, model) ?? catalog.find((g) =>
		g.providerId === model.providerId && g.catalogIssue?.failure === "version_unsupported")?.usage;
	const rules = permissionModeLabel(permission);
	const option = (label: string) => <LaunchOption label={label} checked onSelect={() => {}} />;
	const pill = (
		<AgentLaunchMenu
			surface={running ? "running" : "new"}
			choice={choice} model={missingModel ? "" : selected} effort={currentEffort}
			selectedUsage={running ? undefined : account}
			workRefusal={refusal}
			rows={{
				work: {
					value: workLabel(choice === "auto" ? null : choice),
					content: <LaunchWorkOptions level={choice === "auto" ? null : choice} onSelect={choose} previews={{
						hard: refusedHard ? { refusal: refusedHard } : { label: hard + " " + extra },
						medium: { label: everyday + " " + extra },
						easy: { label: easy + " " + effortLabel("medium") },
					}} />,
				},
				model: {
					value: choice === "auto" ? automatic : selected,
					content: <LaunchModelList groups={catalog}
						selected={choice === "auto" ? null : missingModel ? undefined : model}
						auto={running ? undefined : { onSelect: () => choose("auto") }}
						onSelect={(id, value) => {
							const existing = catalog.find((g) => g.providerId === id && g.models.some((m) => m.value === value));
							setManual(existing ? undefined : { providerId: id, model: value });
							setNamed(existing?.models.find((m) => m.value === value)?.label ?? value);
							choose(null);
						}} />,
				},
				effort: currentEffort ? {
					beside: effort && choice ? currentEffort : undefined,
					value: (!choice || choice === "medium") && !effort ? automatic + " · " + currentEffort : currentEffort,
					content: <LaunchEffortOptions value={effort ?? (choice === "hard" ? "xhigh" : null)}
						auto={{ current: model.previewEffort }} options={efforts.map((value) => ({ value, label: effortLabel(value) }))} onSelect={setEffort} />,
				} : undefined,
				account: running || !account ? undefined : {
					value: account.accountName, beside: hand ? "Home" : undefined, content: option(account.accountName),
				},
				computer: { value: t("common.backend.thisComputer"), content: option(t("common.backend.thisComputer")) },
				permissions: {
					value: rules,
					beside: permission === "skip_permissions" ? rules : undefined,
					content: <LaunchPermissionOptions value={permission} options={permissions} onSelect={setPermission} />,
				},
			}}
		/>
	);
	return (
		<main className="@container/chat mx-auto max-w-3xl pt-10">
			<ChatComposerShell
				notices={refusal && <WorkProviderRefusal byKind disabled start={() => {}} refusal={refusal} />}
				input={{ value: running ? "" : lang === "ko" ? "릴리스 빌드가 왜 두 번 서명되는지 찾아 고쳐 주세요." : "Find why the release signs twice and fix it.", onValueChange() {} }}
				controls={<Button type="button" size="icon-sm" variant="ghost" className="rounded-full bg-glass-tint-hover" aria-label={t("team.composer.attach")}><Plus /></Button>}
				launch={pill}
				onSubmit={() => {}}
				action={<ChatComposerSendButton disabled={!!refusal} />}
			/>
		</main>
	);
}
createRoot(document.getElementById("root")!).render(<Fixture />);
