import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { KeepWhole } from "@/components/common/KeepWhole";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { confirmServerId, type ServerIdNotice, serverIdNotices } from "@/lib/ipc/serverIds";
import { refusalDetails } from "@/lib/settings/serverPhones";
import { showErrorToast } from "@/lib/toast";
import { isMainWindow } from "@/lib/workspace/window/windows";

/** The servers whose ID the person has to look at, read with each `pass` of the
 *  backends watch and after each answer. */
export function useServerIds(pass: unknown, enabled = true) {
	const [notices, setNotices] = useState<readonly ServerIdNotice[]>([]);
	const reading = useRef(0);
	const readAgain = useCallback(async () => {
		const turn = ++reading.current;
		try {
			const read = await serverIdNotices();
			if (turn === reading.current) setNotices(read);
			return read;
		} catch (error) {
			console.error("[server ids]", error);
			return [];
		}
	}, []);
	useEffect(() => {
		void pass;
		if (enabled) void readAgain();
		return () => {
			reading.current++;
		};
	}, [pass, enabled, readAgain]);
	return { notices, readAgain };
}

export function ServerIdExplanation({
	notice,
	other,
	first,
}: {
	notice: ServerIdNotice;
	other?: string;
	first?: ReactNode;
}) {
	return (
		<>
			{other !== undefined ? (
				<KeepWhole text={t("settings.backends.serverId.shared", { other })} name={other} />
			) : notice.news === "first" && first ? (
				first
			) : (
				t(`settings.backends.serverId.${notice.news}`)
			)}
			{other === undefined && !isMainWindow() && (
				<span className="mt-2 block text-xs text-muted-foreground">
					{t("settings.backends.serverId.mainWindow")}
				</span>
			)}
		</>
	);
}

type ServerAnswer = {
	notice: ServerIdNotice;
	server: string;
	onAnswered: () => Promise<readonly ServerIdNotice[]>;
};

export function ConfirmServerButton({
	notice,
	server,
	onAnswered,
	answers,
	disabled,
	variant = "outline",
}: ServerAnswer & {
	variant?: "default" | "outline";
	answers?: (click: { detail: number }) => boolean;
	disabled?: boolean;
}) {
	const [busy, setBusy] = useState(false);
	if (notice.sharedWith !== null || !isMainWindow()) return null;
	const confirm = async () => {
		setBusy(true);
		try {
			await confirmServerId(notice);
		} catch (error) {
			showErrorToast(t("settings.backends.serverId.failed", { error: refusalDetails(error) }));
		} finally {
			await onAnswered();
			setBusy(false);
		}
	};
	return (
		<Button
			type="button"
			size="sm"
			variant={variant}
			disabled={disabled || busy}
			aria-label={`${t("settings.backends.serverId.confirm")}: ${server}`}
			onClick={(click) => {
				if (!answers || answers(click)) void confirm();
			}}
		>
			{t("settings.backends.serverId.confirm")}
		</Button>
	);
}

export function ServerIdLine({
	nameOf,
	...answer
}: ServerAnswer & { nameOf: (profileId: string) => string }) {
	const { notice } = answer;
	const other = notice.sharedWith === null ? undefined : nameOf(notice.sharedWith);
	return (
		<div data-server-id className="flex flex-col items-start gap-2">
			<span className="text-xs text-status-warn">
				<ServerIdExplanation notice={notice} other={other} />
			</span>
			<ConfirmServerButton {...answer} />
		</div>
	);
}
