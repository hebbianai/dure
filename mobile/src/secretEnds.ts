import { invoke } from "./invokeCommand";

export interface End {
	readonly conversation: string;
	readonly seq: number;
	readonly agent?: string;
}

export async function acknowledgeEnd(id: string, { conversation, seq }: End) {
	const reply = await invoke<{ result: string }>("hub_secret", { id, input: { op: "told", conversation, seq } }).catch(() => undefined);
	return reply?.result === "told";
}

/** A conversation can be mounted behind the list, or the app in the background. */
export function foreground(node: HTMLElement, tell: () => void, visible = () => true) {
	let shown = false;
	const stop = () => {
		observer.disconnect();
		document.removeEventListener("visibilitychange", check);
	};
	function check() {
		if (shown && node.isConnected && document.visibilityState === "visible" && visible()) {
			stop();
			tell();
		}
	}
	const observer = new IntersectionObserver(([entry]) => {
		shown = entry.isIntersecting;
		check();
	});
	document.addEventListener("visibilitychange", check);
	observer.observe(node);
	return stop;
}
