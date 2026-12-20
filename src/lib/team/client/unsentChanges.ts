// The person's changes that are not out, as the store holds them: those this
// device keeps until the host answers, and those that did not go out, which
// only some clients keep.
import { keptChange, type TeamCommand, type TeamRefused, type TeamReply, type TeamUnsentChange } from "@/lib/team/client/contract";
import { closedPlaces } from "@/lib/team/client/placeConflicts";
import { UNREACHABLE } from "@/lib/team/client/reads";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { WorkspaceState } from "@/lib/team/client/workspaceState";
import type { ConversationId, OrganizationId, TeamNotice, TeamOutcome } from "@/lib/team/teamModel";

const NOT_SENT = "not_sent";

export function createUnsentChanges(
	client: Pick<TeamClient, "unsent" | "tryAgain" | "tryAllAgain" | "letGo">,
	heldOf: (organization: OrganizationId) => WorkspaceState | undefined,
	update: (organization: OrganizationId, change: (held: WorkspaceState) => WorkspaceState) => void,
) {
	/** Counts the refusals, to name each. */
	let refusals = 0;
	/** What the device keeps now, or of it only what `told` takes. Says
	 * whether it could be read. */
	const read = async (
		organization: OrganizationId,
		told: (change: TeamUnsentChange, held: WorkspaceState) => boolean = () => true,
	) => {
		let unsent: Awaited<ReturnType<TeamClient["unsent"]>>;
		try {
			unsent = await client.unsent(organization);
		} catch {
			return false;
		}
		if ("refused" in unsent) return false;
		const all = unsent;
		update(organization, (held) => {
			const shown = all.filter((change) => told(change, held));
			// Named by its message, so that it stays the same one when read again.
			const kept = shown.flatMap((change) =>
				change.notSent ? [{ ...change, id: `kept-${change.message}`, notice: change.notSent }] : [],
			);
			return {
				...held,
				unsent: shown.filter((change) => !change.notSent),
				refused: [...held.refused.filter((change) => !change.notSent), ...kept],
			};
		});
		return true;
	};
	/** The host refused what was kept for these messages: where the device
	 * keeps it no longer, its words stay here, with the reason. One it still
	 * keeps was not judged, or stands here with its reason already. Where its
	 * list can't be read (`listed`), it is the reason that tells: no answer
	 * leaves the change kept. */
	const refusedAfter = (
		organization: OrganizationId,
		before: readonly TeamUnsentChange[],
		refused: readonly { message: string; notice: TeamNotice }[],
		listed: boolean,
	) =>
		update(organization, (held) => {
			const gone = refused.flatMap(({ message, notice }) => {
				const change = before.find((kept) => kept.message === message);
				const kept = listed
					? [...held.unsent, ...held.refused.filter((each) => each.notSent)].some((each) => each.message === message)
					: [NOT_SENT, "unavailable", "busy"].includes(notice.reason);
				return change && !kept ? [{ ...change, id: `refusal-${++refusals}`, notice }] : [];
			});
			if (gone.length === 0) return held;
			return {
				...held,
				unsent: held.unsent.filter((each) => !gone.some((change) => change.message === each.message)),
				refused: [...held.refused, ...gone],
			};
		});
	/** A change to `message` went through: what was refused of it before is
	 * past. */
	const changed = (organization: OrganizationId, message: string) =>
		update(organization, (held) => {
			const refused = held.refused.filter((each) => each.change === "post" || each.message !== message);
			return refused.length === held.refused.length ? held : { ...held, refused };
		});
	const closed = (organization: OrganizationId): readonly ConversationId[] => {
		const held = heldOf(organization);
		return held ? closedPlaces(held.placeConflicts, held.listed) : [];
	};
	return {
		read,
		/** What the device keeps changed, here or in another window. A post that
		 * just goes out is kept too, and is no change without an answer yet. */
		heard: (organization: OrganizationId) =>
			read(
				organization,
				({ notSent, message }, { unsent, refused }) =>
					notSent !== undefined || [...unsent, ...refused].some((each) => each.message === message),
			),
		/** After `command` got `reply`. One the host did not answer is kept, and
		 * leaves the field it was written in for the list of those: it is there
		 * before that lets go of it, also when the device's list can't be read. */
		async after(organization: OrganizationId, command: TeamCommand, reply: TeamReply | TeamRefused | undefined) {
			const kept = keptChange(command);
			if (kept && reply && "refused" in reply && reply.refused.reason === NOT_SENT) {
				await read(organization);
				update(organization, (held) =>
					held.unsent.some((each) => each.message === kept.message)
						? held
						: { ...held, unsent: [...held.unsent, kept] },
				);
				return;
			}
			if (kept && kept.change !== "post" && reply && !("refused" in reply)) changed(organization, kept.message);
			// Another change not taken may be kept to send again, and one taken may
			// have settled one kept: what is kept is read again.
			if (reply === undefined || "refused" in reply || heldOf(organization)?.unsent.length) void read(organization);
		},
		/** Whether a deletion of the person's message `message` would send an
		 * edit kept for it first, into a conversation that is closed: asked of
		 * the device, since another window may have made it. */
		async sendsKeptEdit(organization: OrganizationId, conversation: ConversationId, message: string) {
			if (!closed(organization).includes(conversation)) return false;
			await read(organization);
			const unsent = heldOf(organization)?.unsent ?? [];
			return (
				closed(organization).includes(conversation) &&
				unsent.some((kept) => kept.change === "edit" && kept.message === message)
			);
		},
		/** Sends the change kept for the person's message `message` again. */
		async tryAgain(organization: OrganizationId, message: string): Promise<TeamOutcome> {
			const before = heldOf(organization)?.unsent ?? [];
			let reply: Awaited<ReturnType<TeamClient["tryAgain"]>>;
			try {
				reply = await client.tryAgain(organization, message);
			} catch {
				reply = UNREACHABLE;
			}
			const listed = await read(organization);
			// Nothing is kept any more: another press settled it, or had it
			// refused, so nothing is known to have gone through.
			if (reply === null) return { taken: true };
			if (!("refused" in reply)) {
				changed(organization, message);
				return { taken: true };
			}
			refusedAfter(organization, before, [{ message, notice: reply.refused }], listed);
			return { taken: false, notice: reply.refused };
		},
		/** Sends every kept change again, in order, until one gets no answer:
		 * the ones left say how many. Those of a closed conversation stay
		 * until the person writes there anyway. */
		async tryAllAgain(organization: OrganizationId): Promise<TeamOutcome> {
			const before = heldOf(organization)?.unsent ?? [];
			let again: Awaited<ReturnType<TeamClient["tryAllAgain"]>>;
			try {
				again = await client.tryAllAgain(organization, closed(organization));
			} catch {
				again = UNREACHABLE;
			}
			const listed = await read(organization);
			// A result tells of its refusals too: an answer is what has `answered`.
			if (!("answered" in again)) return { taken: false, notice: again.refused };
			refusedAfter(organization, before, again.refused, listed);
			return again.unsent > 0
				? { taken: false, notice: { reason: NOT_SENT, count: again.unsent } }
				: { taken: true };
		},
		/** The person took the words of the refusal `id` back, or needs them no
		 * more. */
		close(organization: OrganizationId, id: string) {
			const closed = heldOf(organization)?.refused.find((each) => each.id === id);
			if (closed?.notSent) void client.letGo?.(organization, closed.message);
			update(organization, (held) => ({ ...held, refused: held.refused.filter((each) => each.id !== id) }));
		},
	};
}
