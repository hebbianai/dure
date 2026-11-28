import providers from "@/contracts/generated/providerInputWhileWorking.json";

const accepting: ReadonlySet<string> = new Set(providers);

/** Whether a provider's own terminal prompt takes typed input while a turn
 * runs, queueing it or steering the turn with it. Generated from the
 * execution adapter's reviewed table, never a second list. The Host still
 * admits or refuses each prompt; this only lets a composer offer Send during
 * a turn. It imports nothing else, so the phone's build can share it. */
export function providerAcceptsInputWhileWorking(provider: string): boolean {
	return accepting.has(provider);
}
