// What one app window tells all of them, each value under an event of its
// own and named by the window that told it. Every window hears it, the one
// that told it too; what does not read as the event's value is let go.
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { disposableListener } from "@/lib/platform/disposableListener";
import { emitWhenReady, listenWhenReady } from "@/lib/platform/tauriBridge";

/** This window's label, or nothing outside the app. */
export function currentWindowLabel(): string | undefined {
	try {
		return getCurrentWebviewWindow().label;
	} catch {
		return undefined;
	}
}

/** Tells every window `value` under `event`, as this window's. */
export function tellWindows(event: string, value: unknown): void {
	const window = currentWindowLabel();
	if (window === undefined) return;
	void emitWhenReady(event, { window, value }).catch(() => {});
}

const record = (value: unknown): Record<string, unknown> | undefined =>
	typeof value === "object" && value !== null && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: undefined;

/** Hears what windows tell under `event` until the returned stop: each
 * value as `read` reads it, with the window that told it. */
export function hearWindows<T>(
	event: string,
	read: (value: unknown) => T | undefined,
	heard: (window: string, value: T) => void,
): () => void {
	return disposableListener(
		listenWhenReady<unknown>(event, ({ payload }) => {
			const told = record(payload);
			if (typeof told?.window !== "string") return;
			const value = read(told.value);
			if (value !== undefined) heard(told.window, value);
		}),
	);
}
