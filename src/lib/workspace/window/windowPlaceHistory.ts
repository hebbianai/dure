import type { SidebarTab } from "@/lib/sidebar/sidebarTabs";

export type WindowPlace =
	| { kind: "work"; key: string }
	| { kind: "new" }
	| { kind: "channels" }
	| { kind: "space"; space: string; pane?: string; tab: SidebarTab };
export type HistoryDirection = "back" | "forward";

export function sameWindowPlace(
	a: WindowPlace | undefined,
	b: WindowPlace,
): boolean {
	if (a?.kind !== b.kind) return false;
	if (a.kind === "work" && b.kind === "work") return a.key === b.key;
	if (a.kind === "space" && b.kind === "space")
		return a.space === b.space && a.pane === b.pane && a.tab === b.tab;
	return true;
}

/** One cursor in visit order. Availability is read at use time, never from
 * list order or from the connectivity of a place's runtime. */
export class WindowPlaceHistory {
	private back: WindowPlace[] = [];
	private forward: WindowPlace[] = [];
	current: WindowPlace | undefined;

	visit(place: WindowPlace | undefined): void {
		if (!place || sameWindowPlace(this.current, place)) return;
		// Mounting a cold Space fills in its pane; it is still the same visit.
		const filling =
			this.current?.kind === "space" &&
			place.kind === "space" &&
			this.current.space === place.space &&
			this.current.tab === place.tab &&
			this.current.pane === undefined;
		if (!filling && this.current) this.push(this.back, this.current);
		this.current = place;
		if (!filling) this.forward = [];
	}

	canMove(
		direction: HistoryDirection,
		available: (place: WindowPlace) => boolean,
	): boolean {
		return this.stack(direction).some(
			(place) => !sameWindowPlace(this.current, place) && available(place),
		);
	}

	move(
		direction: HistoryDirection,
		available: (place: WindowPlace) => boolean,
	): WindowPlace | undefined {
		const source = this.stack(direction);
		while (source.length) {
			const target = source.pop();
			if (
				!target ||
				sameWindowPlace(this.current, target) ||
				!available(target)
			)
				continue;
			if (this.current)
				this.push(
					this.stack(direction === "back" ? "forward" : "back"),
					this.current,
				);
			this.current = target;
			return target;
		}
		return undefined;
	}

	private stack(direction: HistoryDirection): WindowPlace[] {
		return direction === "back" ? this.back : this.forward;
	}

	private push(stack: WindowPlace[], place: WindowPlace): void {
		stack.push(place);
		if (stack.length > 100) stack.splice(0, stack.length - 100);
	}
}
