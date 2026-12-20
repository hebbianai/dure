/**
 * Settings → Mobile: the phones and codes that are being removed (#2247). Dure
 * goes on by itself; where a server may still let one in, the person can have it
 * asked again, or stop it. What a row says is `removalCopy`'s.
 */

import { QrCode, Smartphone } from "lucide-react";
import { Fragment, useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { FailureLine } from "@/components/settings/FailureLine";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { ErrorText } from "@/components/ui/error-text";
import { listOf, t } from "@/lib/i18n";
import type { Removal } from "@/lib/ipc";
import { removalCopy } from "@/lib/settings/removals";
import { cn } from "@/lib/utils";

export interface RemovalRow {
	readonly removal: Removal;
	readonly retry: () => Promise<void>;
	readonly stop: () => Promise<void>;
}

export function StillBeingRemoved({ rows }: { rows: readonly RemovalRow[] }) {
	if (rows.length === 0) return null;
	return (
		<section className="flex flex-col gap-3 pt-6">
			<h3 className="text-sm font-medium text-foreground">
				{t("settings.mobile.removals.title")}
			</h3>
			<ul className="flex list-none flex-col rounded-xl border border-border">
				{rows.map((row) => (
					<RemovalItem key={row.removal.deviceId} {...row} />
				))}
			</ul>
		</section>
	);
}

function RemovalItem({ removal, retry, stop }: RemovalRow) {
	const [busy, setBusy] = useState<"retry" | "stop" | undefined>();
	const [confirming, setConfirming] = useState(false);
	const [error, setError] = useState<string | undefined>();
	const {
		sentences,
		servers,
		more,
		details,
		attention,
		retry: canRetry,
		stop: canStop,
	} = removalCopy(removal);
	const of = removal.label === null ? "code" : "phone";
	const acknowledge = canStop && servers.length === 0 && !more;
	const name = removal.label ?? t("settings.mobile.removals.code.name");
	const Icon = removal.label === null ? QrCode : Smartphone;
	const run = async (what: "retry" | "stop") => {
		setBusy(what);
		setError(undefined);
		try {
			await (what === "retry" ? retry() : stop());
		} catch (cause) {
			setError(String(cause));
		} finally {
			setBusy(undefined);
			setConfirming(false);
		}
	};
	const text = sentences.map(({ id, servers: named }) => (
		<span key={id} className="block">
			<NamesWhole text={t(id, { servers: named?.join(", ") ?? "" })} names={named ?? []} />
		</span>
	));
	return (
		<li className="flex items-start gap-3 border-b border-border px-4 py-3.5 last:border-b-0">
			<Icon className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
			<div className="flex min-w-0 flex-1 flex-col gap-0.5">
				<span className="text-sm font-medium break-words text-foreground">{name}</span>
				{details !== undefined ? (
					<span role="alert">
						<FailureLine text={text} details={details} />
					</span>
				) : (
					<span
						role={attention ? "alert" : undefined}
						className={cn("text-xs", attention ? "text-status-warn" : "text-muted-foreground")}
					>
						{text}
					</span>
				)}
				{error && <ErrorText className="text-xs">{error}</ErrorText>}
				{(canRetry || canStop) && (
					<div className="flex flex-wrap gap-2 pt-2">
						{canRetry && (
							<Button
								variant="outline"
								size="sm"
								aria-label={`${t("common.retry")}: ${name}`}
								disabled={busy !== undefined}
								onClick={() => void run("retry")}
							>
								{busy === "retry" ? t("settings.mobile.removals.retrying") : t("common.retry")}
							</Button>
						)}
						{canStop && (
							<Button
								variant={canRetry ? "ghost" : "outline"}
								size="sm"
								aria-label={`${t(acknowledge ? "common.done" : "settings.mobile.removals.stopAsk")}: ${name}`}
								disabled={busy !== undefined}
								onClick={() => (acknowledge ? void run("stop") : setConfirming(true))}
							>
								{t(acknowledge ? "common.done" : "settings.mobile.removals.stopAsk")}
							</Button>
						)}
					</div>
				)}
			</div>
			<Dialog
				open={confirming}
				onOpenChange={(open) => {
					if (!open && busy === undefined) setConfirming(false);
				}}
			>
				<DialogContent showCloseButton={false}>
					<DialogHeader>
						<DialogTitle>{t(`settings.mobile.removals.${of}.stopTitle`)}</DialogTitle>
						<DialogDescription>
							{servers.length === 0
								? t(`settings.mobile.removals.${of}.stopTextUnsure`)
								: t(`settings.mobile.removals.${of}.${more ? "stopTextMore" : "stopText"}`, {
										servers: listOf(servers),
									})}
						</DialogDescription>
					</DialogHeader>
					<DialogActionFooter
						onCancel={() => setConfirming(false)}
						confirmLabel={t("settings.mobile.removals.stop")}
						busyLabel={t("settings.mobile.removals.stopping")}
						busy={busy === "stop"}
						variant="destructive"
						onConfirm={() => void run("stop")}
					/>
				</DialogContent>
			</Dialog>
		</li>
	);
}

/** `text` with the list of `names` in it, each kept on one line. */
function NamesWhole({ text, names }: { text: string; names: readonly string[] }) {
	const list = names.join(", ");
	if (!list) return text;
	const [before, ...after] = text.split(list);
	return (
		<>
			{before}
			{names.map((name, index) => (
				<Fragment key={name}>
					{index > 0 && ", "}
					<span className="whitespace-nowrap">{name}</span>
				</Fragment>
			))}
			{after.join(list)}
		</>
	);
}
