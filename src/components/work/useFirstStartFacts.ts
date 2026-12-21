import { useEffect, useRef, useState } from "react";
import { useServerPhones } from "@/components/settings/useServerPhones";
import { hubDevices, type PairedDevice } from "@/lib/ipc/system";
import {
	firstConversationFacts,
	type FirstConversationFacts,
	type FirstStartFacts,
} from "@/lib/onboarding/firstStartHints";
import { phonesOf, SERVER_PHONES_SINCE } from "@/lib/settings/serverPhones";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversationsState } from "@/lib/team/direct/directConversations";

/** A legacy device record alone can be an unused pairing offer. */
function phoneConnected(devices: readonly PairedDevice[]): boolean | undefined {
	if (
		devices.some(
			(device) =>
				device.redeemed?.connected ||
				["on", "paused", "update_phone"].includes(device.alerts?.state ?? ""),
		)
	)
		return true;
	return devices.some((device) => device.redeemed === undefined)
		? undefined
		: false;
}

/** Bounded reads of existing conversations, without a second message store. */
export function useFirstStartFacts(
	direct: DirectConversationsState,
	{
		started,
		hasAgents,
		visible,
	}: { started: boolean; hasAgents: boolean; visible: boolean },
): FirstStartFacts {
	const cached = useRef(
		new Map<
			string,
			{
				through: number;
				observed: number;
				facts?: FirstConversationFacts;
				pending?: Promise<void>;
			}
		>(),
	);
	const foundReply = useRef(false);
	const [replied, setReplied] = useState(false);
	const [words, setWords] = useState<
		ReadonlyMap<string, FirstConversationFacts | undefined>
	>(new Map());
	useEffect(() => {
		if (!visible || replied) return;
		let active = true;
		const list = directConversations();
		const rows = direct.rows.slice(0, 20);
		const keys = new Set(rows.map((row) => row.key));
		for (const key of cached.current.keys())
			if (!keys.has(key)) cached.current.delete(key);
		// Serial reads stop as soon as one real follow-up settles New and Reply.
		void (async () => {
			for (const row of rows) {
				if (!active || foundReply.current) break;
				const workspace = list.workspaceOf(row.source.profile);
				if (!workspace) continue;
				let entry = cached.current.get(row.key);
				if (!entry) {
					entry = { through: 0, observed: -1 };
					cached.current.set(row.key, entry);
				}
				// A list update can arrive while the previous read is still running.
				await entry.pending;
				if (!active || foundReply.current) break;
				if (entry.observed >= row.newest.seq) continue;
				const kept = entry;
				kept.pending = (async () => {
					const answer = await workspace.client.query(workspace.organization, {
						read: "timeline",
						conversation: row.conversation,
						range: { after: kept.through },
						limit: 100,
					});
					if (!("answer" in answer) || answer.answer !== "messages") return;
					let facts = firstConversationFacts(
						row,
						answer,
						workspace.person,
						kept.facts,
					);
					let through =
						answer.messages[answer.messages.length - 1]?.seq ?? kept.through;
					if (answer.more && !facts.replied) {
						// Bound an old or busy transcript; skipped history stays unknown.
						const latest = await workspace.client.query(
							workspace.organization,
							{
								read: "timeline",
								conversation: row.conversation,
								range: "latest",
								limit: 100,
							},
						);
						if ("answer" in latest && latest.answer === "messages") {
							facts = firstConversationFacts(
								row,
								{
									...latest,
									messages: latest.messages.filter(
										(message) => message.seq > through,
									),
								},
								workspace.person,
								facts,
							);
							through = Math.max(
								through,
								latest.messages[latest.messages.length - 1]?.seq ?? through,
							);
						}
					}
					kept.facts = facts;
					kept.through = through;
					kept.observed = row.newest.seq;
					if (facts.replied) foundReply.current = true;
				})().catch(() => undefined);
				await kept.pending;
				kept.pending = undefined;
			}
			if (active) {
				setWords(
					new Map(
						rows.map((row) => [row.key, cached.current.get(row.key)?.facts]),
					),
				);
				setReplied(foundReply.current);
			}
		})();
		return () => {
			active = false;
		};
	}, [direct.rows, visible, replied]);
	const rows = direct.rows.map((row) => ({ row, facts: words.get(row.key) }));
	const [local, setLocal] = useState<readonly PairedDevice[]>();
	const enabled = visible && replied;
	const serversEnabled = enabled && SERVER_PHONES_SINCE !== undefined;
	const servers = useServerPhones(serversEnabled);
	useEffect(() => {
		if (!enabled) return;
		let active = true;
		void hubDevices().then(
			(devices) => {
				if (active) setLocal(devices);
			},
			() => {
				if (active) setLocal(undefined);
			},
		);
		return () => {
			active = false;
		};
	}, [enabled]);
	const phones =
		local &&
		phoneConnected([
			...local,
			...servers.rows.flatMap(({ read }) => phonesOf(read)),
		]);
	const phonesRead =
		local !== undefined &&
		(!serversEnabled ||
			(servers.loaded &&
				servers.rows.every(({ read }) => read.kind === "read")));
	return {
		read:
			direct.sources.length > 0 &&
			direct.sources.every(({ state }) => state === "ready") &&
			!direct.more &&
			direct.rows.length <= 20,
		hasAgents: hasAgents || direct.rows.length > 0,
		started,
		replied,
		rows,
		phone: phones === true ? true : phonesRead ? phones : undefined,
	};
}
