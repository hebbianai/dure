import { secretCalls } from "@/lib/ipc/personalWorkspace";
import { createValueStore } from "@/lib/state/broadcast";
import { count, record, text } from "@/lib/team/client/wireReaders";

// The main window shows one at a time. The rest stay with their cards,
// including when there is no window or another notice has the corner.
export const secretEnd = createValueStore<{
	agent: string;
	shown(): void;
	dismiss(): void;
} | undefined>(undefined);

export async function readSecretEnds() {
	if (secretEnd.get()) return;
	const notices = record(await secretCalls.notices().catch(() => undefined))?.notices;
	if (!Array.isArray(notices) || secretEnd.get()) return;
	const { conversation, seq, agent } = record(notices[0]) ?? {};
	if (!text(conversation) || !count(seq) || !text(agent)) return;
	let told: Promise<unknown> | undefined;
	secretEnd.set({
		agent,
		shown() {
			told ??= secretCalls.told(conversation, seq).catch(() => undefined);
		},
		async dismiss() {
			const acknowledged = await told;
			secretEnd.set(undefined);
			if (record(acknowledged)?.schemaVersion === 1) void readSecretEnds();
		},
	});
}

/** A mounted card can be outside the viewport or in a hidden window. */
export function whenShown(tell: () => void) {
	return (node: HTMLElement | null) => {
		if (!node) return;
		let visible = false;
		const stop = () => {
			observer.disconnect();
			document.removeEventListener("visibilitychange", check);
		};
		const check = () => {
			if (visible && document.visibilityState === "visible") {
				stop();
				tell();
			}
		};
		const observer = new IntersectionObserver(([entry]) => {
			visible = entry.isIntersecting;
			check();
		});
		document.addEventListener("visibilitychange", check);
		observer.observe(node);
		return stop;
	};
}
