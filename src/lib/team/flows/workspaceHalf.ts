// The workspace half of the flows (#1422, contract D0 sections 4.3 and 6):
// founding and deleting a workspace this computer hosts, the hosted list,
// removing a member and leaving; and the workspaces themselves with their
// people, as the Channels view's store already reads them from the device
// client. Pure over its ports: the app's native calls
// (`src/lib/ipc/teamFlows.ts`) and the store's state. Everything that
// decides is Rust's: the keys, the seal, the system's prompt or its native
// dialog, and what the log says of who is in.
import { t } from "@/lib/i18n";
import { outcome } from "@/lib/team/flows/joinFlows";
import type {
	TeamFlowsActions,
	TeamFlowsSnapshot,
	TeamHostedWorkspace,
	TeamMember,
	TeamPairedPhone,
	TeamStranded,
	TeamWorkspace,
} from "@/lib/team/flows/flowsModel";
import { moment } from "@/lib/team/client/wireReaders";
import type { WorkspaceState } from "@/lib/team/client/workspaceState";
import type {
	OrganizationId,
	PrincipalId,
	TeamOutcome,
} from "@/lib/team/teamModel";

/** The app's native calls for hosting and membership, each as it answers. */
export interface TeamWorkspaceCalls {
	/** Founds a workspace this computer hosts, sealed at the person's prompt. */
	create(name: string | { agentQuestions: string }, displayName: string): Promise<unknown>;
	/** The workspaces this computer's hub hosts. */
	hosted(): Promise<unknown>;
	deleteHosted(organization: OrganizationId): Promise<unknown>;
	/** Freezes a workspace this computer's hub hosts; no key. */
	freeze(organization: OrganizationId): Promise<unknown>;
	/** Opens it again, as an owner on this device, at the system's prompt. */
	unfreeze(organization: OrganizationId): Promise<unknown>;
	removeMember(
		organization: OrganizationId,
		principal: PrincipalId,
	): Promise<unknown>;
	leave(organization: OrganizationId): Promise<unknown>;
	/** The phones paired with this computer's hub. */
	phones(): Promise<unknown>;
	/** The workspaces this device may forget here now, and why. */
	forgettable(): Promise<unknown>;
	forget(organization: OrganizationId): Promise<unknown>;
	/** What this computer's hub says of the team space: why it can't found
	 * a workspace now, if it says so before it is asked. */
	space(): Promise<{ hosting?: string } | undefined>;
}

interface WorkspaceHalfSnapshot {
	hosting: TeamFlowsSnapshot["hosting"];
	hosted: readonly TeamHostedWorkspace[];
	hostedRead: boolean;
	/** The workspaces this device may forget here now, and why. */
	forgettable: ReadonlyMap<OrganizationId, TeamStranded>;
}

type WorkspaceHalfActions = Pick<
	TeamFlowsActions,
	| "create"
	| "removeMember"
	| "leave"
	| "freeze"
	| "unfreeze"
	| "deleteHosted"
	| "forget"
	| "readHosting"
>;

export interface WorkspaceHalf {
	subscribe(listener: () => void): () => void;
	getSnapshot(): WorkspaceHalfSnapshot;
	actions: WorkspaceHalfActions;
	/** Reads the hosted workspaces and the paired phones again. */
	refresh(): Promise<void>;
}

type Doc = Record<string, unknown>;

const record = (value: unknown): Doc | undefined =>
	typeof value === "object" && value !== null && !Array.isArray(value)
		? (value as Doc)
		: undefined;
const text = (value: unknown): value is string =>
	typeof value === "string" && value.length > 0;

/** Each item that reads, in order; one that does not is left out. */
function each<T>(value: unknown, read: (item: unknown) => T | undefined): T[] {
	return Array.isArray(value) ? value.flatMap((item) => read(item) ?? []) : [];
}

const STATES: readonly TeamHostedWorkspace["state"][] = [
	"active",
	"frozen",
	"unavailable",
];

/** The hub's list, as `hub_team_list` answers it. */
export function readHosted(value: unknown): TeamHostedWorkspace[] {
	return each(value, (item) => {
		const doc = record(item);
		const state = STATES.find((each) => each === doc?.state);
		if (!doc || !text(doc.organization) || !state) return undefined;
		return {
			id: doc.organization,
			name: text(doc.name) ? doc.name : t("team.workspace.unnamed"),
			state,
			created: doc.founded === true,
			...(doc.agentQuestions === true && { agentQuestions: true as const }),
		};
	});
}

/** The paired phones, as the hub lists them. */
export function readPhones(value: unknown): TeamPairedPhone[] {
	return each(value, (item) => {
		const doc = record(item);
		if (!doc || !text(doc.device_id) || typeof doc.label !== "string")
			return undefined;
		return { id: doc.device_id, label: doc.label };
	});
}

/** Organization ids, as the native side lists them. */
/** Each workspace this device may forget, by why: one it reads as neither
 * is passed over. */
function readForgettable(value: unknown): ReadonlyMap<OrganizationId, TeamStranded> {
	const read = each(value, (item) => {
		const doc = record(item);
		if (!doc || !text(doc.organization)) return undefined;
		const organization = doc.organization;
		if (doc.because === "hosted_elsewhere")
			return { organization, stranded: { because: "hosted_elsewhere" } as const };
		return doc.because === "silent" && moment(doc.sinceMs)
			? { organization, stranded: { because: "silent" as const, sinceMs: doc.sinceMs } }
			: undefined;
	});
	return new Map(read.map(({ organization, stranded }) => [organization, stranded]));
}

const readFounded = (value: unknown) => {
	const doc = record(value);
	return doc && text(doc.organization)
		? { organization: doc.organization }
		: undefined;
};

const done = () => ({});

/** The workspaces this app holds keys for, with their people, as the
 * Channels view's store read them: from the log the device client
 * followed, never the host's word. A workspace whose people were not read
 * yet shows nobody, and this person as a member, so no owner's control
 * shows before the log says so. The person's personal workspace (#2651) is
 * none of them: nobody else comes in, and its own switch is all it has. */
export function flowsWorkspaces(
	workspaces: ReadonlyMap<OrganizationId, WorkspaceState>,
	hosted: readonly TeamHostedWorkspace[] = [],
): TeamWorkspace[] {
	// Not named by this device's record, nor by its host yet (never, while
	// team chat is off): this computer's hub knows its own.
	const here = new Map(hosted.map((each) => [each.id, each.name]));
	return [...workspaces.values()].flatMap(({ workspace, people }) => {
		if (workspace.personal) return [];
		const members: TeamMember[] = [...people.values()].flatMap((person) =>
			person.kind === "person" && !person.gone
				? [
						{
							principal: person.id,
							displayName: person.name,
							handle: person.handle,
							role: person.role ?? "member",
							you: person.id === workspace.principal,
						},
					]
				: [],
		);
		return [
			{
				id: workspace.id,
				name: workspace.name ?? here.get(workspace.id) ?? t("team.workspace.unnamed"),
				role: members.find((member) => member.you)?.role ?? "member",
				manages: workspace.manages === true,
				members,
			},
		];
	});
}

/** The workspace half over `calls`. `membershipChanged` is told when this
 * app's workspaces changed, or with an organization when its people did:
 * the store reads them again. */
export function createWorkspaceHalf(
	calls: TeamWorkspaceCalls,
	membershipChanged: (organization?: OrganizationId) => void,
): WorkspaceHalf {
	let snapshot: WorkspaceHalfSnapshot = {
		hosting: { available: true, phones: [] },
		hosted: [],
		hostedRead: false,
		forgettable: new Map(),
	};
	const listeners = new Set<() => void>();
	const set = (change: Partial<WorkspaceHalfSnapshot>) => {
		snapshot = { ...snapshot, ...change };
		for (const listener of listeners) listener();
	};
	// Only the newest reading lands: an older one that answers late changes
	// nothing.
	let reading = 0;
	const refresh = async () => {
		const mine = ++reading;
		const [hosted, phones, forgettable, space] = await Promise.all([
			calls.hosted().then(readHosted, () => undefined),
			calls.phones().then(readPhones, () => []),
			calls.forgettable().then(readForgettable, () => undefined),
			calls.space().catch(() => undefined),
		]);
		if (mine !== reading) return;
		set({
			hosting: space?.hosting
				? { available: false, reason: `hosting.${space.hosting}` }
				: { available: true, phones },
			...(hosted ? { hosted, hostedRead: true } : {}),
			...(forgettable ? { forgettable } : {}),
		});
	};
	/** A request's outcome; once taken, what it changed is read again. */
	const changing = async <Taken extends object>(
		request: Promise<TeamOutcome<Taken>>,
		hosting: boolean,
		people?: OrganizationId,
	): Promise<TeamOutcome<Taken>> => {
		const answered = await request;
		if (answered.taken) {
			membershipChanged(people);
			if (hosting) void refresh();
		}
		return answered;
	};
	return {
		subscribe(listener) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		getSnapshot: () => snapshot,
		refresh,
		actions: {
			create: async (draft) => {
				// The required name changes shape so an older app or host refuses
				// this request even if it ignores unknown optional fields.
				const name = draft.agentQuestions ? { agentQuestions: draft.name } : draft.name;
				const founded = await changing(
					outcome(
						() => calls.create(name, draft.displayName),
						readFounded,
					),
					true,
				);
				// Why this computer can't host is known from now on: the dialog
				// says it before the next try, until a reading says otherwise.
				if (!founded.taken && founded.notice.reason.startsWith("hosting.")) {
					set({ hosting: { available: false, reason: founded.notice.reason } });
				}
				return founded;
			},
			removeMember: (organization, principal) =>
				changing(
					outcome(() => calls.removeMember(organization, principal), done),
					false,
					organization,
				),
			leave: (organization) =>
				changing(
					outcome(() => calls.leave(organization), done),
					true,
				),
			// The workspace stays as it is here; the hub's list says frozen.
			freeze: (organization) =>
				changing(outcome(() => calls.freeze(organization), done), true),
			unfreeze: (organization) =>
				changing(outcome(() => calls.unfreeze(organization), done), true),
			deleteHosted: (organization) =>
				changing(
					outcome(() => calls.deleteHosted(organization), done),
					true,
				),
			forget: async (organization) => {
				const forgot = await changing(
					outcome(() => calls.forget(organization), done),
					true,
				);
				// Refused, its reason may have gone: what may be forgotten is
				// read again.
				if (!forgot.taken) void refresh();
				return forgot;
			},
			readHosting: refresh,
		},
	};
}
