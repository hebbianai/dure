import { useId, useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { ErrorText } from "@/components/ui/error-text";
import { InsetPanel } from "@/components/ui/inset-panel";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import type { AccountToShare } from "@/lib/agents/accountConversationSharing";
import { t } from "@/lib/i18n";
import { splitAfter } from "@/lib/ui/splitAfter";
import { PROVIDERS, type Provider } from "@/types";

/** Asks before a switch makes accounts share their conversations (#2046):
 * what changes, where each old folder stays and how many files stay only
 * there. Sharing is a choice of its own, so the button that restarts the
 * agent never stands for it. */
export function AccountSharingDialog({
	provider,
	target,
	accounts,
	nameOf,
	busy,
	failure,
	onCancel,
	onConfirm,
}: {
	provider: Provider;
	/** The account the agent moves to, as the menu names it. */
	target: string;
	accounts: readonly AccountToShare[];
	nameOf(accountId: string): string;
	busy: boolean;
	failure?: string;
	onCancel(): void;
	onConfirm(): void;
}) {
	const [agreed, setAgreed] = useState(false);
	const choice = useId();
	const label = PROVIDERS[provider].label;
	const several = accounts.length > 1;
	const first = nameOf(accounts[0]?.accountId ?? "");
	return (
		<Dialog open onOpenChange={(open) => !open && !busy && onCancel()}>
			<DialogContent className="sm:max-w-md">
				<DialogHeader>
					<DialogTitle>
						{t("agents.accountSharing.title", { account: target })}
					</DialogTitle>
					<DialogDescription>
						{t(
							several
								? "agents.accountSharing.introMany"
								: "agents.accountSharing.introOne",
							{ provider: label, account: first },
						)}
					</DialogDescription>
				</DialogHeader>
				<InsetPanel className="border-border bg-muted/40">
					<p className="text-xs text-muted-foreground">
						{t("agents.accountSharing.oldFolders")}
					</p>
					<dl className="mt-2 space-y-2">
						{accounts.map(({ accountId, keptFolder, staysBehind }) => (
							<div key={accountId}>
								<dt className="text-xs font-medium">{nameOf(accountId)}</dt>
								<dd className="mt-0.5 font-mono text-[11px] text-muted-foreground select-text">
									{/* A line ends after a slash, inside a name only when the
									    name alone is longer than a line. */}
									{splitAfter(keptFolder, "/").map((part, index) => (
										<span
											// The parts of one path never change places.
											key={`${index}:${part}`}
											className="inline-block max-w-full wrap-anywhere"
										>
											{part}
										</span>
									))}
								</dd>
								{staysBehind > 0 && (
									<dd className="mt-0.5 text-xs text-muted-foreground">
										{staysBehind === 1
											? t("agents.accountSharing.staysBehindOne")
											: t("agents.accountSharing.staysBehindMany", {
													count: staysBehind,
												})}
									</dd>
								)}
							</div>
						))}
					</dl>
				</InsetPanel>
				<div className="flex items-center justify-between gap-3">
					<Label
						htmlFor={choice}
						className="min-w-0 cursor-pointer text-sm leading-relaxed"
					>
						{t(
							several
								? "agents.accountSharing.agreeMany"
								: "agents.accountSharing.agreeOne",
							{ account: first },
						)}
					</Label>
					<Switch
						id={choice}
						checked={agreed}
						onCheckedChange={setAgreed}
						disabled={busy}
					/>
				</div>
				<ErrorText>{failure}</ErrorText>
				<DialogActionFooter
					onCancel={onCancel}
					confirmLabel={t("agents.accountSharing.confirm")}
					busyLabel={t("agents.accountSharing.confirming")}
					busy={busy}
					disabled={!agreed}
					onConfirm={onConfirm}
				/>
			</DialogContent>
		</Dialog>
	);
}
