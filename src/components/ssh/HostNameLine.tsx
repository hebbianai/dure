import type { ReactNode } from "react";
import { HostNameText } from "@/components/ssh/HostNameText";
import { Button } from "@/components/ui/button";
import { Titled } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/** What sets the width of the word at the row's end, and of the room kept for
 *  it: the button's own size and the 1px border every Button has. */
const CONNECT_SIZE = "px-1 text-xs leading-4 font-medium";
const STATE_SIZE = "text-[10px] leading-4";

/** A copy of `text` that only takes its width: not in the row's text, to a
 *  reader or to a copy. */
function Room({ text, className }: { text: string; className?: string }) {
	return (
		<span
			aria-hidden
			data-text={text}
			className={cn("invisible whitespace-nowrap before:content-[attr(data-text)]", className)}
		/>
	);
}

/**
 * A Host's name, whole, with what stands beside it: its key mark and fold arrow
 * right after a name of one line, and Connect, or the state in its place, at the
 * row's end. They all stand on the name's first line, which keeps their room
 * free; its later lines take the whole width. Under a longer name the marks
 * stand at the end of that first line, before Connect, where no wrapping moves
 * them.
 *
 * The first line's room floats before the name, while the controls themselves
 * come after it, on a layer over that line: Tab and a reader meet the name, its
 * marks and then Connect.
 */
export function HostNameLine({
	name,
	keyMark,
	fold,
	registered = false,
	refusal,
	onConnect,
}: {
	name: string;
	keyMark?: ReactNode;
	fold?: ReactNode;
	/** Says so beside the name, or under one too long to share its line. */
	registered?: boolean;
	/** Why this computer can't connect to it, in place of Connect. */
	refusal?: string;
	onConnect: () => void;
}) {
	const endRoom =
		refusal === undefined ? (
			<Room text={t("ssh.hosts.connect")} className={cn("border-x", CONNECT_SIZE)} />
		) : (
			<Room text={t("ssh.aliasRoute.unsupported")} className={STATE_SIZE} />
		);
	return (
		<span
			data-slot="host-name-line"
			className="relative block min-w-0 flex-1 text-xs leading-4 text-sidebar-foreground"
		>
			<span className="flow-root">
				<span aria-hidden className="float-right flex h-4 gap-2 pl-2">
					{keyMark && <span className="w-3" />}
					{fold && <span className="w-3" />}
					{endRoom}
				</span>
				{/* Half a pixel down: the height a one-line label of the sidebar has. */}
				<HostNameText text={name} className="relative top-[0.5px]" />
			</span>
			{registered && (
				// From the name's last line on: a name that leaves no room beside it
				// takes that line, and the word goes under it.
				<span className="-mt-4 flex flex-wrap gap-x-2">
					<Room text={name} className="h-4 max-w-full overflow-hidden" />
					<span className="flex min-w-0 gap-2 overflow-hidden">
						{/* This config destination also has a registered projection. */}
						<span className="shrink-0 text-[10px] leading-4 text-muted-foreground">
							{t("ssh.hosts.registered")}
						</span>
						{endRoom}
					</span>
				</span>
			)}
			<span className="absolute inset-x-0 top-0 flex h-4 items-center gap-2">
				<Room
					text={name}
					// The arrow alone stands 16px further from a name that leaves the
					// space, as in every sidebar folder row.
					className={cn("min-w-0 overflow-hidden", !keyMark && "after:pl-4 after:content-['']")}
				/>
				{keyMark}
				{fold}
				{refusal === undefined ? (
					<Button
						type="button"
						variant="ghost"
						size="xs"
						className={cn(
							String.raw`ml-auto h-auto py-0 text-muted-foreground opacity-0 group-hover/ssh:opacity-100 [.group\/ssh:focus-within_:where(&)]:opacity-100`,
							CONNECT_SIZE,
						)}
						title={t("ssh.hosts.openTerminal")}
						onClick={(event) => {
							event.stopPropagation();
							onConnect();
						}}
					>
						{t("ssh.hosts.connect")}
					</Button>
				) : (
					// A state, so it never truncates. Its tooltip says why, on hover and
					// on keyboard focus; a press reaches the row, which explains it too.
					<Titled title={refusal}>
						<button
							type="button"
							className={cn(
								"ml-auto shrink-0 rounded-sm whitespace-nowrap text-muted-foreground focus-visible:ring-1 focus-visible:ring-ring focus-visible:outline-none",
								STATE_SIZE,
							)}
						>
							{t("ssh.aliasRoute.unsupported")}
						</button>
					</Titled>
				)}
			</span>
		</span>
	);
}
