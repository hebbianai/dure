import { useEffect, useState, useSyncExternalStore } from "react";
import { secretCalls } from "@/lib/ipc/personalWorkspace";
import { createValueStore } from "@/lib/state/broadcast";
import { count, record, text } from "@/lib/team/client/wireReaders";

const connections = createValueStore(0);
export function secretWorkspaceOpened() {
	connections.set(connections.get() + 1);
}

export interface SecretEnd {
	agent: string;
	shown(): void;
	dismiss(): void;
}

// Only the main window asks, once the corner is available. A hidden
// window or a competing prompt leaves the queue with the cards.
export function useSecretEnd(available: boolean) {
	const connection = useSyncExternalStore(connections.subscribe, connections.get);
	const [notice, show] = useState<SecretEnd>();
	useEffect(() => {
		if (!available || !connection) return;
		let turn = 0;
		const read = async () => {
			const mine = ++turn;
			if (document.visibilityState !== "visible") return show(undefined);
			const notices = record(await secretCalls.notices().catch(() => undefined))?.notices;
			if (mine !== turn || !Array.isArray(notices)) return;
			const { conversation, seq, agent } = record(notices[0]) ?? {};
			if (!text(conversation) || !count(seq) || !text(agent)) return;
			let told: Promise<unknown> | undefined;
			const acknowledge = () => told ??= secretCalls.told(conversation, seq).catch(() => undefined);
			show({
				agent,
				shown: acknowledge,
				async dismiss() {
					const acknowledged = await acknowledge();
					if (mine !== turn) return;
					show(undefined);
					if (record(acknowledged)?.schemaVersion === 1) void read();
				},
			});
		};
		void read();
		document.addEventListener("visibilitychange", read);
		return () => {
			turn++;
			document.removeEventListener("visibilitychange", read);
			show(undefined);
		};
	}, [available, connection]);
	return available ? notice : undefined;
}

/** A mounted card can be outside the viewport or in a hidden window. */
export function whenShown(tell: () => void) {
	return (node: HTMLElement | null) => {
		if (!node) return;
		// A workspace can reopen unattended. Wheel and touch are input,
		// while scrolling to restore the conversation is automatic.
		const inputs = ["keydown", "click", "wheel", "touchmove"];
		let visible = false;
		const stop = () => {
			observer.disconnect();
			for (const input of inputs) window.removeEventListener(input, check, true);
		};
		const check = () => {
			if (visible && document.visibilityState === "visible") {
				stop();
				tell();
			}
		};
		const observer = new IntersectionObserver(([entry]) => {
			visible = entry.isIntersecting;
		});
		for (const input of inputs) window.addEventListener(input, check, { capture: true, passive: true });
		observer.observe(node);
		return stop;
	};
}
