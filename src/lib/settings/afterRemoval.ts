import { create } from "zustand";

/**
 * Whether the person removed a phone here, and the servers whose sentence about
 * the phones that aren't confirmed they closed since. It lives as long as the app
 * runs and not with the page: a server that was away at the removal says later
 * which phones it has (#2247).
 */
interface AfterRemoval {
	readonly removed: boolean;
	/** By backend profile. */
	readonly closed: ReadonlySet<string>;
}

export const useAfterRemoval = create<AfterRemoval>(() => ({ removed: false, closed: new Set() }));

/** The person removed a phone: every server counts again. */
export const phoneRemoved = () => useAfterRemoval.setState({ removed: true, closed: new Set() });

export const closeUnmatched = (profileId: string) =>
	useAfterRemoval.setState(({ closed }) => ({ closed: new Set(closed).add(profileId) }));
