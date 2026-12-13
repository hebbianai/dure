import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Check, Copy } from "lucide-react";
import { Fragment } from "react";
import { useCopyFeedback } from "@/components/common/useCopyFeedback";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/** A command to run in a terminal, on its own line: a click anywhere on it
 *  copies it. `wrap` shows all of it, for a command the person should read
 *  before running it; otherwise it stays on one line and is cut. */
export function CopyableCommand({
	command,
	wrap = false,
	write = writeText,
	className,
}: {
	command: string;
	wrap?: boolean;
	/** Clipboard writer, for a surface outside the desktop app. */
	write?: (text: string) => Promise<void>;
	className?: string;
}) {
	const { status, copy } = useCopyFeedback({ resetMs: 1500, write });
	return (
		<button
			type="button"
			aria-label={t("onboarding.checklist.copyCommand", { command })}
			className={cn(
				"flex min-w-0 gap-2 rounded-sm bg-surface-sunken px-2.5 text-left transition-colors hover:bg-glass-tint-hover",
				wrap
					? "items-start border border-glass-hairline py-1.5"
					: "h-8 items-center",
				className,
			)}
			// The visible command remains available for manual copying.
			onClick={() => void copy(command)}
		>
			<span
				className={cn(
					"min-w-0 flex-1 font-mono text-[11px]/5 text-muted-foreground",
					wrap ? "break-words" : "truncate",
				)}
			>
				{wrap ? <WholeWords text={command} /> : command}
			</span>
			<span className={cn("shrink-0", wrap && "mt-1")}>
				{status === "copied" ? (
					<Check className="size-3 text-status-done" />
				) : (
					<Copy className="size-3 text-muted-foreground" />
				)}
			</span>
		</button>
	);
}

/** `text` wrapped only at its spaces: a browser also breaks after a hyphen,
 *  which would split an option from its dash. */
function WholeWords({ text }: { text: string }) {
	return text.split(" ").map((word, index) => (
		<Fragment key={index}>
			{index > 0 && " "}
			<span className="inline-block max-w-full">{word}</span>
		</Fragment>
	));
}
