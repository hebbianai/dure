import { useCallback, useEffect, useId, useRef, useState } from "react";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import type { ConversationKey, TeamOutcome, TeamSecretActions } from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { t } from "@/lib/i18n";
import { pastesLines, secretValueProblem } from "@/lib/team/askCard";

/** Why the typed value can't be given, by the words that say so. */
const VALUE_PROBLEM = {
	lines: "team.secret.valueLines",
	control: "team.secret.valueControl",
	short: "team.secret.valueShort",
	long: "team.secret.valueLong",
} as const;

export function SecretForm({ label, off, ready = true, give, cancel, cancelText, check, conversation, seq }: {
	check?: TeamSecretActions["check"];
	conversation?: ConversationKey;
	seq?: number;
	label: string;
	off: boolean;
	ready?: boolean;
	give: (value: string) => void;
	cancel: () => void;
	cancelText: string;
}) {
	const id = useId();
	const [room, setRoom] = useState<TeamOutcome>();
	useEffect(() => {
		if (!check || conversation === undefined || seq === undefined) return;
		let current = true;
		void settle(() => check(conversation, seq)).then((result) => { if (current) setRoom(result); });
		return () => { current = false; };
	}, [check, conversation, seq]);
	// The value is in the box alone, never in this card's state: what is
	// kept is whether there is one and why it can't be given. The box is
	// emptied when it goes, as on Give.
	const box = useRef<HTMLInputElement | null>(null);
	const holdBox = useCallback((node: HTMLInputElement) => {
		box.current = node;
		return () => {
			node.value = "";
			box.current = null;
		};
	}, []);
	const [typed, setTyped] = useState<{ filled: boolean; problem?: ReturnType<typeof secretValueProblem> }>({
		filled: false,
	});
	const [joined, setJoined] = useState(false);
	const { problem } = typed;
	if (check && !room?.taken) return <>
		{room ? <TeamInlineNotice notice={room.notice} /> : t("common.loading")}
		<Button type="button" size="xs" variant="outline" disabled={off} onClick={cancel}>{cancelText}</Button>
	</>;
	return (
		<form
			className="flex flex-col gap-1.5"
			onSubmit={(event) => {
				event.preventDefault();
				event.stopPropagation();
				const value = box.current?.value ?? "";
				if (off || !ready || value === "" || secretValueProblem(value) !== undefined) return;
				// Out of the box at once: the backend holds it now.
				if (box.current) box.current.value = "";
				setTyped({ filled: false });
				give(value);
			}}
		>
			<Label htmlFor={id} className="text-[length:inherit] leading-[inherit] font-normal text-muted-foreground">
				{label}
			</Label>
			<Input
				id={id}
				type="password"
				autoComplete="off"
				autoCapitalize="off"
				autoCorrect="off"
				spellCheck={false}
				ref={holdBox}
				className="h-auto min-h-7 text-[length:inherit] leading-[inherit]"
				disabled={off}
				onPaste={(event) => {
					// A box of one line joins pasted lines into one value.
					if (!pastesLines(event.clipboardData.getData("text"))) return;
					event.preventDefault();
					setJoined(true);
				}}
				onChange={(event) => {
					const value = event.target.value;
					setJoined(false);
					setTyped({ filled: value !== "", problem: value === "" ? undefined : secretValueProblem(value) });
				}}
			/>
			{(joined || problem !== undefined) && (
				<p className="m-0 text-muted-foreground">{t(VALUE_PROBLEM[joined ? "lines" : (problem ?? "lines")])}</p>
			)}
			<div className="flex flex-wrap gap-1.5">
				<Button
					type="submit"
					size="xs"
					wrap
					className="text-[length:inherit] leading-[inherit]"
					disabled={off || !ready || !typed.filled || problem !== undefined}
				>
					{t("team.secret.give")}
				</Button>
				<Button
					type="button"
					size="xs"
					wrap
					variant="outline"
					className="text-[length:inherit] leading-[inherit] font-normal"
					disabled={off}
					onClick={cancel}
				>
					{cancelText}
				</Button>
			</div>
		</form>
	);
}
