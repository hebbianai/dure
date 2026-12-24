import {
	backendProfileDeclares,
	listDureBackendProfilesIfAny,
} from "@/lib/ipc/dureBackendProfiles";

/** What a backend lists when the login an agent still runs on, chosen while
 * a switch to another login waits, keeps it and ends that switch (#3836). */
export const KEEP_CURRENT_LOGIN_CAPABILITY =
	"agent_runtime.transition.keep_current_login.v1";

/** Whether `profileId`'s backend keeps the login an agent still runs on when
 * the person chooses it while a switch waits, as this computer pinned that
 * backend: false when it needs an update for that, undefined when it can't be
 * told (no backend route, an unread or unknown profile). */
export async function backendKeepsCurrentLogin(
	profileId: string | undefined,
	list: typeof listDureBackendProfilesIfAny = listDureBackendProfilesIfAny,
): Promise<boolean | undefined> {
	if (profileId === undefined) return undefined;
	let profiles: Awaited<ReturnType<typeof list>>;
	try {
		profiles = await list();
	} catch {
		return undefined;
	}
	if (!profiles.some((profile) => profile.id === profileId)) return undefined;
	return backendProfileDeclares(
		profileId,
		profiles,
		KEEP_CURRENT_LOGIN_CAPABILITY,
	);
}

/** The login to keep when the person picks `pickedId` where the account menu
 * offered to stay on the account the agent still runs on (#3836): the agent's
 * own reference ID, which the menu's choice for a remote login may not be.
 * Undefined for any other pick, which switches as before. */
export function keptLoginOf({
	pickedId,
	referenceId,
	current,
	waiting,
	underWay,
}: {
	readonly pickedId: string | null;
	/** The login the agent runs on, as its runtime names it. */
	readonly referenceId: string | null | undefined;
	/** The menu's choice for that login. */
	readonly current: { readonly id: string } | undefined;
	/** The account the switch that waits goes to, and whether it can end so. */
	readonly waiting:
		| { readonly accountId: string | null; readonly keepsCurrent?: boolean }
		| undefined;
	/** The last switch came back under way. */
	readonly underWay: boolean;
}): string | undefined {
	if (!underWay || referenceId == null || current === undefined)
		return undefined;
	if (pickedId !== current.id || waiting?.keepsCurrent !== true)
		return undefined;
	return waiting.accountId === current.id ? undefined : referenceId;
}
