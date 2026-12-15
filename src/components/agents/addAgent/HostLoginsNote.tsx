import { RotateCw } from "lucide-react";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import { KeepWhole } from "@/components/common/KeepWhole";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";

/** What the account picker says of an SSH Host backend's logins it can't
 * offer (#1432): that they could not be read, with a way to read them again,
 * or, when the backend has none, the command that adds one there. Signing in
 * happens on the backend, so it is text to copy, not a button. */
export function HostLoginsNote({
	host,
	failed,
	retry,
	empty,
	addLogin,
}: {
	host: string;
	failed: boolean;
	retry(): void;
	empty: boolean;
	addLogin?: string;
}) {
	if (failed) {
		return (
			<div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-meta">
				<span className="text-destructive">
					<KeepWhole
						text={t("agents.account.hostLoginsFailed", { host })}
						name={host}
					/>
				</span>
				<Button
					type="button"
					variant="ghost"
					size="xs"
					className="text-meta"
					onClick={retry}
				>
					<RotateCw />
					{t("common.retry")}
				</Button>
			</div>
		);
	}
	if (!empty || !addLogin) return null;
	return (
		<div className="flex flex-col gap-1.5 text-meta text-muted-foreground" data-selectable>
			<span>
				<KeepWhole text={t("agents.account.addHostLogin", { host })} name={host} />
			</span>
			<CopyableCommand command={addLogin} wrap />
		</div>
	);
}
