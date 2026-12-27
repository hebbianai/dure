// Pure metadata model for the Work conversation list row hover card.
// All facts come from what it is given, which the frontend store already
// holds: hovering a row opens no chat session. The one thing its hook may
// ask a backend for is the names of a remote backend's logins, once for the
// window (`useLoginLabel`, #3901).

import { agentTargetBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentAccountLabel } from "@/lib/agents/agentLaunchCredential";
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { humanizeModelId } from "@/lib/agents/providerModels";
import { t } from "@/lib/i18n";
import type { DureAgentRuntimeLaunchSelectionV1 } from "@/lib/ipc/dureAgentRuntime";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import type { TeamParty } from "@/lib/team/teamModel";
import { cloudProvider } from "@/lib/work/cloudPlace";
import { type Agent, PROVIDERS, type Project, type Provider } from "@/types";

export type WorkRowHoverEnvironmentKind = "local" | "server" | "cloud";

export interface WorkRowHoverInfo {
	readonly title: string;
	readonly repository?: string;
	readonly branch?: string;
	readonly environment?: {
		readonly kind: WorkRowHoverEnvironmentKind;
		readonly label: string;
	};
	readonly provider?: {
		readonly id: Provider;
		readonly label: string;
		readonly model?: string;
	};
	/** The account the agent runs on, by its label; "Default" for its
	 * provider's own login. The row itself names it only while the person
	 * must act on it (#3901). */
	readonly account?: string;
}

interface HoverLaunchPresentation {
	readonly routeAuthority: { readonly profileId: string };
	readonly launchSelection?: Pick<DureAgentRuntimeLaunchSelectionV1, "model">;
}

interface HoverSshHost {
	readonly id: string;
	readonly name: string;
}

interface HoverWorkRow {
	readonly agent?: { readonly app: Agent };
	readonly direct?: {
		readonly source: { readonly profile: string };
		readonly with?: readonly TeamParty[];
	};
	readonly child?: { readonly profile: string };
}

/** Long direct-only titles can still clip in the sidebar even without a local
 * agent record. */
const LONG_TITLE_CHARS = 24;

/** What a backend says of the agent of a conversation. */
function rowParty(row: HoverWorkRow): TeamParty | undefined {
	return row.direct?.with?.find(({ kind }) => kind === "agent");
}

/** Whether hovering `row` has anything useful to show beyond a short label. */
export function canShowWorkRowHoverCard(
	row: HoverWorkRow,
	title: string,
): boolean {
	if (row.agent) return true;
	const profile = row.direct?.source.profile ?? row.child?.profile;
	if (profile !== undefined && profile !== LOCAL_BACKEND_PROFILE) return true;
	const party = rowParty(row);
	if (party?.provider || party?.project) return true;
	return title.trim().length > LONG_TITLE_CHARS;
}

/** Formats a project's repository identity for display: `github.com/owner/repo`
 * becomes `owner/repo`, falling back to the project name when no origin key is
 * recorded. */
export function formatWorkRowRepository(
	project: Pick<Project, "name" | "repositoryKey"> | undefined,
): string | undefined {
	if (!project) return undefined;
	const key = project.repositoryKey?.trim();
	if (key) {
		const slash = key.indexOf("/");
		const path = slash > 0 ? key.slice(slash + 1).trim() : "";
		if (path) return path;
		return key;
	}
	const name = project.name.trim();
	return name || undefined;
}

/** Resolves the synchronous metadata displayed inside a Work list row's hover
 * card. Any unknown fact is omitted rather than guessed. */
export function resolveWorkRowHoverInfo({
	row,
	title,
	projects,
	sshHosts,
	launchPresentations,
	observedPlace,
	accountLabel,
}: {
	readonly row: HoverWorkRow;
	readonly title: string;
	readonly projects: readonly Project[];
	readonly sshHosts: readonly HoverSshHost[];
	readonly launchPresentations: Readonly<
		Record<string, HoverLaunchPresentation | undefined>
	>;
	readonly observedPlace?: "cloud";
	/** Names a login by its label where the agent runs (`loginLabel`).
	 * Without it the card names no account. */
	readonly accountLabel?: (referenceId: string) => string;
}): WorkRowHoverInfo {
	const agent = row.agent?.app;
	if (!agent) {
		const profile = row.direct?.source.profile ?? row.child?.profile;
		// What its backend says of an agent this app doesn't list (#3622).
		const party = rowParty(row);
		return {
			title,
			...(party?.project ? { repository: party.project } : {}),
			...(profile && profile !== LOCAL_BACKEND_PROFILE
				? {
						environment: {
							kind: "server",
							label: sshHosts.find((host) => host.id === profile)?.name ?? profile,
						},
					}
				: {}),
			...(party?.provider
				? { provider: { id: party.provider, label: PROVIDERS[party.provider].label } }
				: {}),
		};
	}

	const project = projects.find((each) => each.id === agent.projectId);
	const repository = formatWorkRowRepository(project);
	const branch = agent.branch.trim() || undefined;

	let environment: WorkRowHoverInfo["environment"];
	if (observedPlace === "cloud") {
		environment = {
			kind: "cloud",
			label: cloudProvider(agent.provider)?.name ?? "Cloud",
		};
	} else {
		const backendProfileId = agentManagerBackendProfileId(agent);
		const isRemote =
			project?.sshHostId !== undefined ||
			(backendProfileId !== undefined &&
				backendProfileId !== LOCAL_BACKEND_PROFILE);
		if (isRemote) {
			const hostName =
				sshHosts.find((host) => host.id === project?.sshHostId)?.name ??
				(backendProfileId && backendProfileId !== LOCAL_BACKEND_PROFILE
					? backendProfileId
					: undefined) ??
				t("common.remote");
			environment = { kind: "server", label: hostName };
		} else {
			environment = {
				kind: "local",
				label: t("common.backend.thisComputer"),
			};
		}
	}

	const expectedProfileId = agentTargetBackendProfileId(agent, projects);
	const presentation = launchPresentations[agent.id];
	const rawModel =
		expectedProfileId !== undefined &&
		presentation?.routeAuthority.profileId === expectedProfileId
			? presentation.launchSelection?.model?.trim()
			: undefined;
	const model = rawModel ? humanizeModelId(rawModel) : undefined;

	const account = accountLabel && agentAccountLabel(agent, accountLabel);

	return {
		title,
		...(repository ? { repository } : {}),
		...(branch ? { branch } : {}),
		environment,
		provider: {
			id: agent.provider,
			label: PROVIDERS[agent.provider].label,
			...(model ? { model } : {}),
		},
		...(account ? { account } : {}),
	};
}
