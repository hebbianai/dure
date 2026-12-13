import type { ReactNode } from "react";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import { useSshRefusal } from "@/components/ssh/useSshRefusal";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import type { SshRefusalView } from "@/lib/ssh/sshHostRefusal";
import { cn } from "@/lib/utils";

/** Why Dure did not log in to a Host and what to do about it: the sentence,
 *  then each step with its command on a line of its own. */
function SshRefusalNotice({
	refusal,
	onRetry,
	busy = false,
	className,
}: {
	refusal: SshRefusalView;
	onRetry?: () => void;
	busy?: boolean;
	className?: string;
}) {
	return (
		<div
			role="alert"
			className={cn("w-full max-w-md space-y-2 text-left text-xs", className)}
		>
			<p className="break-words text-foreground">{refusal.message}</p>
			{refusal.steps.map(({ text, command }) => (
				<div key={text} className="space-y-1.5">
					<p className="break-words text-muted-foreground" data-selectable>
						{text}
					</p>
					{command && <CopyableCommand command={command} wrap className="w-full" />}
				</div>
			))}
			{onRetry && (
				<Button
					type="button"
					size="xs"
					variant="outline"
					onClick={onRetry}
					disabled={busy}
				>
					{t("common.retry")}
				</Button>
			)}
		</div>
	);
}

/** A failure from a Host: the notice for a refused host key, `children` (the
 *  screen's own way to show `error`) for any other. `busy` holds Try again
 *  while the screen is already trying. */
export function SshFailure({
	error,
	onRetry,
	busy,
	className,
	children,
}: {
	error: string | null | undefined;
	onRetry?: () => void;
	busy?: boolean;
	className?: string;
	children: ReactNode;
}) {
	const { refusal, pending } = useSshRefusal(error);
	if (pending) return null;
	if (!refusal) return children;
	return (
		<SshRefusalNotice
			refusal={refusal}
			onRetry={onRetry}
			busy={busy}
			className={className}
		/>
	);
}
