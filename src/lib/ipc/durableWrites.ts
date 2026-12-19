import { invoke } from "@tauri-apps/api/core";

// The app process numbers the writes to each store its windows share; see
// durable_writes.rs. `shown` is the number this window's own storage shows.

/** Reserves the number of this turn's write. */
export const takeDurableWrite = (store: string, shown: number) =>
	invoke<number>("durable_write_take", { store, shown });

/** The newest write's number, for a turn that only reads. */
export const newestDurableWrite = (store: string, shown: number) =>
	invoke<number>("durable_write_newest", { store, shown });

/** Counts a turn that went ahead without seeing the newest write, over all
 * windows since the app started. */
export const countUnseenDurableWrite = (store: string) =>
	invoke<number>("durable_write_unseen", { store });
