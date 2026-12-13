import type { MainWindowMirrorTransport } from "@/lib/workspace/window/mainWindowMirror";

/** One process's events between the main window and the others. What crosses
 * is cloned, as it is between real windows. */
export function mainWindowMirrorBus<Fact>() {
	const factListeners = new Set<(payload: unknown) => void>();
	const requestListeners = new Set<() => void>();
	const destroyedListeners = new Set<() => void>();
	const published: Fact[] = [];
	const listen = async <Listener>(
		listeners: Set<Listener>,
		listener: Listener,
	) => {
		listeners.add(listener);
		return () => void listeners.delete(listener);
	};
	const deliver = (payload: unknown) => {
		for (const listener of factListeners) listener(structuredClone(payload));
	};
	const transport: MainWindowMirrorTransport = {
		emitFact: async (payload) => {
			published.push(structuredClone(payload) as Fact);
			deliver(payload);
		},
		listenFact: (listener) => listen(factListeners, listener),
		emitRequest: async () => {
			for (const listener of requestListeners) listener();
		},
		listenRequests: (listener) => listen(requestListeners, listener),
		listenMainWindowDestroyed: (listener) =>
			listen(destroyedListeners, listener),
	};
	const destroyMain = () => {
		for (const listener of destroyedListeners) listener();
	};
	return {
		transport,
		published,
		deliver,
		destroyMain,
		factListeners,
		requestListeners,
		destroyedListeners,
	};
}
