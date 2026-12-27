import type { HubSessions } from "./allSessions";
import iconKey from "./assets/icon-key.svg";
import { element } from "./dom";
import { t } from "./i18n";
import { computerNotice } from "./phoneUpdateView";
import { invoke } from "./invokeCommand";

interface End {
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
	let watching = true;
	const stop = () => {
		watching = false;
		observer.disconnect();
		document.removeEventListener("visibilitychange", check);
	};
	function check() {
		if (watching && shown && node.isConnected && document.visibilityState === "visible" && visible()) {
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

export function endLine(computer: string, agent: string | undefined, close: () => void) {
	const words = element("span", "phone-update__words");
	words.style.overflowWrap = "anywhere";
	const sentence = agent ? t("team.secret.stopNotice", { agent }) : t("team.secret.stopNoticeUnnamed");
	const reason = element("span", "secret-end");
	// Korean keeps words together. Offer breaks at hyphens before splitting a long name.
	sentence.split("-").forEach((part, index) => {
		if (index) reason.append("-", element("wbr"));
		reason.append(part);
	});
	words.append(reason, element("br"), computer);
	return computerNotice(iconKey, words, close);
}

/** One read per connection or return to the list from the background.
 * Keep a reply behind an open conversation until the list itself is shown. */
export function createSecretEnds(visible: () => boolean) {
	const checked = new Set<string>();
	let reading: { id: string } | undefined;
	let current: { id: string; end: End; line: HTMLElement; told?: Promise<boolean> } | undefined;
	let stop: (() => void) | undefined;
	let strip: HTMLElement | undefined;
	let hubs: readonly HubSessions[] = [];
	let frame: number | undefined;

	function clear() {
		stop?.();
		current?.line.remove();
		current = undefined;
	}
	function show() {
		const item = current;
		if (!item || !strip?.isConnected || !visible()) return;
		strip.after(item.line);
		stop?.();
		if (!item.told) stop = foreground(item.line.querySelector<HTMLElement>(".secret-end")!, () => {
			item.told ??= acknowledgeEnd(item.id, item.end);
		}, visible);
	}
	async function close() {
		const item = current;
		if (!item) return;
		item.told ??= acknowledgeEnd(item.id, item.end);
		const told = await item.told;
		if (current !== item) return;
		clear();
		if (told) checked.delete(item.id);
		schedule();
	}
	function schedule() {
		if (frame !== undefined || current || reading || !strip?.isConnected || !visible()) return;
		const next = hubs.find((hub) => !checked.has(hub.hubId));
		if (!next) return;
		frame = requestAnimationFrame(async () => {
			frame = undefined;
			if (!strip?.isConnected || !visible()) return;
			if (!hubs.some((hub) => hub.hubId === next.hubId)) return schedule();
			const task = { id: next.hubId };
			reading = task;
			checked.add(task.id);
			const reply = await invoke<{ result: string; notice?: End }>("hub_secret", { id: task.id, input: { op: "notice" } }).catch(() => undefined);
			if (reading !== task) return;
			reading = undefined;
			if (reply?.result === "notice" && reply.notice) {
				current = { id: task.id, end: reply.notice, line: endLine(next.hubLabel, reply.notice.agent, close) };
				show();
			} else schedule();
		});
	}
	function reset() {
		checked.clear();
		reading = undefined;
		if (frame !== undefined) cancelAnimationFrame(frame);
		frame = undefined;
		clear();
	}
	function visibility() {
		if (document.visibilityState === "hidden") reset();
		else schedule();
	}
	document.addEventListener("visibilitychange", visibility);
	return {
		listed(list: readonly HubSessions[]) {
			hubs = list.filter((hub) => hub.reachable && hub.secretV1 && hub.secretUntilV1);
			const disconnected = (id: string) => !hubs.some((hub) => hub.hubId === id);
			for (const id of checked) if (disconnected(id)) checked.delete(id);
			if (reading && disconnected(reading.id)) reading = undefined;
			if (current && disconnected(current.id)) clear();
		},
		mount(pull: HTMLElement | undefined | null) {
			strip = pull ?? undefined;
			show();
			schedule();
		},
		dispose() {
			document.removeEventListener("visibilitychange", visibility);
			reset();
		},
	};
}
