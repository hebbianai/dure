import { Fragment } from "react";
import { BreakableCode } from "@/components/common/BreakableCode";
import type { HoverFact, HoverFactGroup } from "@/lib/ui/hoverFacts";
import { cn } from "@/lib/utils";

/** The rows of a hover that lists several facts, for a tooltip's content or
 * its description: a fact's name on the left, which wraps and is never cut,
 * quiet words and the value in columns of their own on the right, and a thin
 * bar under a share. It is at most 256px wide, 280 with the bubble's padding.
 * Nothing in it can be pressed. */
export function HoverFacts({
	heading,
	groups,
}: {
	/** One quiet line on top: what the facts are about. A part that does not
	 * fit beside the one before it starts its own line. */
	heading?: readonly string[];
	groups: readonly HoverFactGroup[];
}) {
	return (
		<span
			data-slot="hover-facts"
			className="grid max-w-64 grid-cols-[minmax(0,1fr)_auto_auto] gap-x-3 gap-y-1 text-left text-wrap [overflow-wrap:anywhere]"
		>
			{heading && (
				<span
					data-slot="hover-facts-heading"
					className="col-span-3 text-meta text-primary-foreground/70"
				>
					{heading.map((part, at) => (
						<Fragment key={part}>
							{at > 0 && " · "}
							<span className="inline-block max-w-full">{part}</span>
						</Fragment>
					))}
				</span>
			)}
			{groups.map(({ name, facts }, at) => (
				<span
					key={name ?? at}
					data-slot="hover-facts-group"
					className={cn(
						"col-span-3 grid grid-cols-subgrid gap-y-1",
						at > 0 && "mt-1",
					)}
				>
					{name && (
						<span className="col-span-3 text-meta font-medium">{name}</span>
					)}
					{facts.map((fact) => (
						<Fact key={fact.id} {...fact} />
					))}
				</span>
			))}
		</span>
	);
}

function Fact({ label, code, detail, value, share }: HoverFact) {
	return (
		<span
			data-slot="hover-fact"
			className="col-span-3 grid grid-cols-subgrid items-baseline"
		>
			<span className={cn(!value && (detail ? "col-span-1" : "col-span-3"))}>
				{code ? <BreakableCode>{label}</BreakableCode> : label}
			</span>
			{detail && (
				<span
					className={cn(
						"text-right text-meta text-primary-foreground/70",
						value ? "whitespace-nowrap" : "col-span-2",
					)}
				>
					{detail}
				</span>
			)}
			{value && (
				<span
					className={cn(
						"text-right whitespace-nowrap tabular-nums",
						!detail && "col-span-2",
					)}
				>
					{value}
				</span>
			)}
			{share && (
				<span
					aria-hidden="true"
					className="col-span-3 mt-0.5 mb-0.5 block h-0.75 overflow-hidden rounded-full bg-primary-foreground/20"
				>
					<span
						data-slot="hover-fact-share"
						data-reached={share.reached || undefined}
						className={cn(
							"block h-full rounded-full",
							share.reached
								? "bg-status-error-inverse"
								: "bg-primary-foreground",
						)}
						style={{ width: `${Math.min(100, Math.max(0, share.pct))}%` }}
					/>
				</span>
			)}
		</span>
	);
}
