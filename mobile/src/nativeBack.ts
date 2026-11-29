import type { PluginListener } from "@tauri-apps/api/core";

/**
 * The last rendered layer supplies its existing back/cancel action. A layer
 * opened outside a render, such as the image viewer, `hold`s Back over it
 * while it is open.
 */
export function createNativeBack() {
	let action: (() => void) | undefined;
	const held: Array<() => void> = [];
	const current = () => held[held.length - 1] ?? action;
	let listener: PluginListener | undefined;
	let syncing = false;
	let disposed = false;
	let failed = false;
	const android = /Android/i.test(navigator.userAgent);

	async function sync(): Promise<void> {
		if (!android || syncing || failed) return;
		syncing = true;
		try {
			// Registration is asynchronous. Re-read the desired state after each
			// native operation so a late registration cannot outlive its screen.
			while (Boolean(listener) !== Boolean(current() && !disposed)) {
				if (listener) {
					await listener.unregister();
					listener = undefined;
				} else {
					const { onBackButtonPress } = await import("@tauri-apps/api/app");
					listener = await onBackButtonPress(() => {
						if (!disposed) current()?.();
					});
				}
			}
		} catch (error) {
			failed = true;
			console.warn("Android back navigation unavailable", error);
		} finally {
			syncing = false;
		}
	}

	return {
		begin() {
			action = undefined;
		},
		bind(callback: () => void, blocked = false): () => void {
			action = blocked ? () => {} : callback;
			return callback;
		},
		commit() {
			void sync();
		},
		/**
		 * Take Back with `callback` until the returned release, over whatever
		 * the renders bind meanwhile. The newest hold answers first.
		 */
		hold(callback: () => void): () => void {
			held.push(callback);
			void sync();
			return () => {
				const place = held.lastIndexOf(callback);
				if (place !== -1) held.splice(place, 1);
				void sync();
			};
		},
		dispose() {
			disposed = true;
			action = undefined;
			held.length = 0;
			void sync();
		},
	};
}
