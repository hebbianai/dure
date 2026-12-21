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
		new Map<string, Promise<FirstConversationFacts | undefined>>(),
	);
	const [words, setWords] = useState<
		ReadonlyMap<string, FirstConversationFacts | undefined>
	>(new Map());
	useEffect(() => {
		if (!visible) return;
		let active = true;
		const list = directConversations();
		const keys = new Set(
			direct.rows.slice(0, 20).map((row) => `${row.key}\n${row.newest.seq}`),
		);
		for (const key of cached.current.keys())
			if (!keys.has(key)) cached.current.delete(key);
		const reads = direct.rows.slice(0, 20).map(async (row) => {
			const key = `${row.key}\n${row.newest.seq}`;
			let pending = cached.current.get(key);
			if (!pending) {
				const workspace = list.workspaceOf(row.source.profile);
				pending = workspace
					? workspace.client
							.query(workspace.organization, {
								read: "timeline",
								conversation: row.conversation,
								range: { after: 0 },
								limit: 100,
							})
							.then(async (answer) => {
								if (!("answer" in answer) || answer.answer !== "messages")
									return;
								const first = firstConversationFacts(
									row,
									answer,
									workspace.person,
								);
								if (!answer.more || first.replied) return first;
								// A first reply can follow a long stretch of agent updates.
								const latest = await workspace.client.query(
									workspace.organization,
									{
										read: "timeline",
										conversation: row.conversation,
										range: "latest",
										limit: 100,
									},
								);
								if (!("answer" in latest) || latest.answer !== "messages")
									return first;
								const last = firstConversationFacts(
									row,
									latest,
									workspace.person,
								);
								return {
									answered: first.answered || last.answered,
									...(last.replied ? { replied: true } : {}),
								};
							})
							.catch(() => undefined)
					: Promise.resolve(undefined);
				cached.current.set(key, pending);
				void pending.then((facts) => {
					if (!facts) cached.current.delete(key);
				});
			}
			return [key, await pending] as const;
		});
		void Promise.all(reads).then((read) => {
			if (active) setWords(new Map(read));
		});
		return () => {
			active = false;
		};
	}, [direct.rows, visible]);
	const rows = direct.rows.map((row) => ({
		row,
		facts: words.get(`${row.key}\n${row.newest.seq}`),
	}));
	const replied = rows.some((each) => each.facts?.replied);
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
		rows,
		phone: phones === true ? true : phonesRead ? phones : undefined,
	};
}
