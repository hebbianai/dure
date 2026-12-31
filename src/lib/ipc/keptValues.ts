// The passwords and keys kept on this computer for a project (#4625), through
// `src-tauri/src/hub/kept_values.rs`. No answer holds a value.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { sameSshAddress, type SshAddress } from "@/lib/ssh/sshAddress";
import { readTeamError } from "@/lib/team/client/contract";
import { count, each, moment, record, text } from "@/lib/team/client/wireReaders";
import type { KeptGive } from "@/lib/team/client/secretActions";
import type { KeptChoices, KeptValue, TeamOutcome } from "@/lib/team/teamModel";

// A removal can run offline. Send the confirmed login alone, never a
// registered host's credentials or a profile that can point elsewhere.
const loginOf = ({ host, port, user }: SshAddress) => ({ host, port, login: user });

type KeptRequest =
	| { do: "list"; target?: Record<string, unknown> }
	| { do: "add"; folder: string; label: string; value: string }
	| { do: "replace"; id: string; value: string }
	| { do: "forget"; id: string }
	| { do: "forgetProject"; folder: string; others: readonly string[]; server?: ReturnType<typeof loginOf> }
	| { do: "forgetServer"; server: ReturnType<typeof loginOf> };

const ask = async (request: KeptRequest) => record(await invoke<unknown>("kept_values", { request }));

export function readServer({ host, port, login }: Record<string, unknown>): SshAddress | undefined {
	return text(login) && login && text(host) && host && count(port) && port > 0 && port <= 65535
		? { host, port, user: login } : undefined;
}

function readKept(value: unknown): KeptValue | undefined {
	const entry = record(value);
	if (!entry || !text(entry.id) || !text(entry.label) || !text(entry.project)) return undefined;
	const given = record(entry.lastGiven);
	return {
		id: entry.id,
		label: entry.label,
		project: entry.project,
		...(text(entry.computer) && entry.computer ? { computer: entry.computer, server: readServer(entry) } : {}),
		...(entry.removing === true && text(entry.profile) ? { profile: entry.profile } : {}),
		...(entry.removing === true && moment(entry.pendingUntilMs) ? { pendingUntilMs: entry.pendingUntilMs, localDeleted: entry.localDeleted === true } : {}),
		...(given && moment(given.atMs) && text(given.agent) ? { lastGiven: { atMs: given.atMs, agent: given.agent } } : {}),
		...(entry.removing === true ? { removing: true as const } : {}),
	};
}

async function outcome<Taken extends object>(asked: () => Promise<Taken>): Promise<TeamOutcome<Taken>> {
	try {
		return { taken: true, ...(await asked()) };
	} catch (error) {
		return { taken: false, notice: readTeamError(error).refused };
	}
}

/** A partial list could turn several candidates into a single preselection.
 * Require the whole list from the desktop for the verified project. */
export function serverChoices(value: unknown, project: string, computer: string): KeptChoices {
	const kept = record(value);
	if (kept?.project !== project || kept.computer !== computer || !Array.isArray(kept.values)) return undefined;
	const values = each(kept.values, readKept);
	if (values.length !== kept.values.length || values.some((item) =>
		item.project !== project || item.computer !== computer || item.removing)) return undefined;
	return { taken: true, project, values };
}

/** Local deletion precedes remote confirmation, which can time out. */
export const onKeptValuesChanged = (read: () => void) => listen("kept-values-changed", () => read());

/** Everything kept, for Settings. Only offer take-back while the profile
 * that can reach the server still exists. */
export const keptValues = () => outcome(async () => {
	const values = each((await ask({ do: "list" }))?.values, readKept);
	if (values.some((value) => value.profile && value.pendingUntilMs)) {
		const profiles = await listDureBackendProfilesIfAny().catch(() => undefined);
		for (const value of values) {
			if (!profiles || !value.profile || !value.server) continue;
			const target = profiles.find((item) => item.id === value.profile)?.target;
			if (target?.source !== "ssh" || !sameSshAddress(value.server, target.remote)) value.profileGone = true;
		}
	}
	return { values };
});

/** What is kept for the project of the agent `target` names, as the backend
 * has it; `undefined` when it has no project on record. */
export async function keptFor(target: Record<string, unknown>): Promise<KeptChoices> {
	const read = await outcome(async () => (await ask({ do: "list", target })) ?? {});
	if (!read.taken) return read.notice.reason.startsWith("hosting.kept_") ? read : undefined;
	const { project, values } = read as { project?: unknown; values?: unknown };
	return text(project) && Array.isArray(values) ? { taken: true, project, values: each(values, readKept) } : undefined;
}

export const addKept = (folder: string, label: string, value: string) =>
	outcome(async () => { await ask({ do: "add", folder, label, value }); return {}; });

/** How many removals did not go through; each stays on the list. */
const removal = (request: KeptRequest) =>
	outcome(async () => { const left = (await ask(request))?.left; return { left: count(left) ? left : 1 }; });
export const replaceKept = (id: string, value: string) => removal({ do: "replace", id, value });
export const forgetKept = (id: string) => removal({ do: "forget", id });
export const forgetKeptOfProject = (folder: string, others: readonly string[], host?: SshAddress) =>
	removal({ do: "forgetProject", folder, others, ...(host && { server: loginOf(host) }) });
export const forgetKeptOfServer = (host: SshAddress) => removal({ do: "forgetServer", server: loginOf(host) });

/** Gives a kept value, or the typed one in `body` while keeping it. */
export const giveKept = (body: Record<string, unknown>, how: KeptGive) =>
	invoke<unknown>("kept_value_give", { body, ...how });
