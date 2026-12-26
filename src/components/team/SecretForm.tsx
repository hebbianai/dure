import { type ReactNode, useCallback, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { FormField } from "@/components/common/FormField";
import { t } from "@/lib/i18n";
import { pastesLines, secretValueProblem } from "@/lib/team/askCard";

/** Why the typed value can't be given, by the words that say so. */
const VALUE_PROBLEM = {
	lines: "team.secret.valueLines",
	control: "team.secret.valueControl",
	short: "team.secret.valueShort",
	long: "team.secret.valueLong",
} as const;

export function SecretForm({ label, off, ready = true, give, giveText, cancel, cancelText }: {
	label: string;
	off: boolean;
	ready?: boolean;
	giveText?: ReactNode;
	give: (value: string) => void;
	cancel: () => void;
	cancelText: string;
}) {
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
	const { problem } = typed;
	return (
		<form
			className="flex flex-col gap-1.5"
			onSubmit={(event) => {
				event.preventDefault();
				event.stopPropagation();
				const value = box.current?.value ?? "";
				if (off || !ready || value === "" || secretValueProblem(value) !== undefined) return;
				// Clear the box before handing the value to the submitter.
				if (box.current) box.current.value = "";
				setTyped({ filled: false });
				give(value);
			}}
		>
			<FormField label={label}>
				<Input
					type="password"
					autoComplete="off"
					autoCapitalize="off"
					autoCorrect="off"
					spellCheck={false}
					ref={holdBox}
					disabled={off}
					onPaste={(event) => {
						// A box of one line joins pasted lines into one value.
						if (!pastesLines(event.clipboardData.getData("text"))) return;
						event.preventDefault();
						event.currentTarget.value = "";
						setTyped({ filled: false, problem: "lines" });
					}}
					onChange={(event) => {
						const value = event.target.value;
						setTyped({ filled: value !== "", problem: value === "" ? undefined : secretValueProblem(value) });
					}}
				/>
			</FormField>
			{problem !== undefined && (
				<p className="m-0 text-muted-foreground">{t(VALUE_PROBLEM[problem])}</p>
			)}
			<div className="@container flex flex-wrap gap-1.5">
				<Button
					type="submit"
					size="xs"
					wrap={!giveText}
					className="text-[length:inherit] leading-[inherit]"
					disabled={off || !ready || !typed.filled || problem !== undefined}
				>
					{giveText ?? t("team.secret.give")}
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
