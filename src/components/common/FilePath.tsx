import { Fragment } from "react";
import { cn } from "@/lib/utils";

/** A path, whole and selectable. It breaks after a folder where it needs more
 *  than a line, not at a hyphen or a space in a name, and its folders keep
 *  their order whatever letters they are written in. */
export function FilePath({ path, className }: { path: string; className?: string }) {
	const names = path.split("/");
	return (
		<code
			dir="ltr"
			data-selectable
			className={cn(
				"min-w-0 whitespace-pre-wrap font-mono text-[11px] text-foreground [overflow-wrap:anywhere]",
				className,
			)}
		>
			{names.map((name, index) => (
				<Fragment key={`${index}:${name}`}>
					{index > 1 && <wbr />}
					<span className="inline-block max-w-full">
						<bdi>{name}</bdi>
						{index < names.length - 1 && "/"}
					</span>
				</Fragment>
			))}
		</code>
	);
}
