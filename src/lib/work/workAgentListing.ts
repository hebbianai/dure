import { listUnlistedAgent } from "@/lib/agents/unlistedAgentListing";
import { createKeyedConcurrencyLimit } from "@/lib/scheduling/keyedConcurrencyLimit";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversations } from "@/lib/team/direct/directConversations";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";

interface Attempt {
	conversation: string;
	seq: number;
	busy: boolean;
	retry: boolean;
}

/**
 * New and the existing direct conversation feed can arrive in either order.
 * Only the main window fills in the missing app agents. No new watch, pane,
 * message or launch is needed.
 */
export function installWorkAgentListing(
	direct: Pick<DirectConversations, "getState" | "subscribe"> = directConversations(),
	list = listUnlistedAgent,
): () => void {
	// A new conversation need not wait behind a page of older ones.
	const limit = createKeyedConcurrencyLimit(1);
	const attempts = new Map<string, Attempt>();
	let pending = useWorkNewStore.getState().started;
	let stopped = false;

	const sync = (picked?: string) => {
		const { rows, sources } = direct.getState();
		const ready = new Set(sources.filter((item) => item.state === "ready").map((item) => item.profile));
		// Presentation cannot insert a second owner of the same bare id.
		// In particular, never overwrite an agent on a different backend.
		const listed = new Set(useStore.getState().agents.map((agent) => agent.id));
		const wanted = new Set<string>();
		const consider = (profile: string, agentId: string, conversation: string, seq: number) => {
			if (listed.has(agentId)) return;
			const key = agentKey(profile, agentId);
			if (wanted.has(key)) return;
			wanted.add(key);
			const previous = attempts.get(key);
			if (previous?.conversation === conversation) {
				if (previous.seq === seq && picked !== key) return;
				if (previous.busy) {
					previous.retry = true;
					return;
				}
			}

			const attempt: Attempt = { conversation, seq, busy: true, retry: false };
			attempts.set(key, attempt);
			const current = () => !stopped && attempts.get(key) === attempt &&
				!useStore.getState().agents.some((agent) => agent.id === agentId);
			const startedHere = (path: string) => {
				const latest = useWorkNewStore.getState().started;
				return latest?.profile === profile && latest.agentId === agentId &&
					latest.conversation === conversation && latest.place === path;
			};
			const priority = picked === key || useWorkConversationStore.getState().selected === key;
			void limit(priority ? `selected\n${profile}` : profile, async () => {
				if (!current()) return;
				try {
					await list(agentId, { work: { profile, current, startedHere } });
				} catch {
					// A new message, selection or reconnection retries only this read.
				} finally {
					attempt.busy = false;
					if (attempt.retry && current()) sync(key);
				}
			});
		};

		for (const row of rows) {
			const { profile } = row.source;
			if (pending?.profile === profile && pending.conversation === row.conversation) pending = null;
			if (row.kind !== "dm" || !ready.has(profile)) continue;
			const [party, other] = row.with.filter((member) => member.kind === "agent");
			if (other || !party?.agentId || party.here === false) continue;
			consider(profile, party.agentId, row.conversation, row.newest.seq);
		}
		if (pending) consider(pending.profile, pending.agentId, pending.conversation, pending.seq);
		for (const key of attempts.keys()) if (!wanted.has(key)) attempts.delete(key);
	};

	const stops = [
		direct.subscribe(() => sync()),
		useWorkNewStore.subscribe(({ started }, before) => {
			if (started !== before.started) {
				pending = started;
				sync(started ? agentKey(started.profile, started.agentId) : undefined);
			}
		}),
		useWorkConversationStore.subscribe(({ selected }, before) => {
			if (selected && selected !== before.selected) sync(selected);
		}),
	];
	sync();
	return () => {
		stopped = true;
		for (const stop of stops) stop();
	};
}
