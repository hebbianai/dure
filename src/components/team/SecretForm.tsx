import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { FormField } from "@/components/common/FormField";
import { keptFailed, KeptPicker } from "@/components/team/KeptValues";
import { t } from "@/lib/i18n";
import { pastesLines, secretLabelProblem, secretValueProblem } from "@/lib/team/askCard";
import type { GivenSecret, KeptChoices, TeamNotice, TeamOutcome } from "@/lib/team/teamModel";
import { projectName } from "@/lib/team/projectDecisions";
import { noticeText } from "@/lib/team/teamNotices";

/** Why the typed value can't be given, by the words that say so. */
const VALUE_PROBLEM = {
	lines: "team.secret.valueLines",
	control: "team.secret.valueControl",
	short: "team.secret.valueShort",
	long: "team.secret.valueLong",
} as const;

const sameName = (one: string, other: string) => one.trim().toLowerCase() === other.trim().toLowerCase();

export function SecretForm({ label, off, ready = true, kept, server, keepAs, onChosen, give, giveText, cancel, cancelText }: {
	label: string;
	off: boolean;
	ready?: boolean;
	giveText?: ReactNode;
	/** What is kept for the agent's project, where a value can be. */
	kept?: KeptChoices;
	server?: { name: string; login: string };
	/** The label to keep a value under: suggested here for the person to
	 * change, or read from a box the caller has. */
	keepAs?: string | (() => string);
	/** Tells which kept value stands in the field, by its label. */
	onChosen?: (label: string | undefined) => void;
	give: (secret: GivenSecret) => Promise<TeamOutcome | undefined> | undefined;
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
	// Nothing until the person chooses: the only value of the project stands
	// in the field from the start, one of several never does. For a request it
	// also has the request's name, so that one press never gives another key.
	const [choice, choose] = useState<{ id?: string }>();
	const [keep, setKeep] = useState(false);
	const [keptNotice, setKeptNotice] = useState<TeamNotice>();
	const keepLabel = useRef<HTMLInputElement>(null);
	// Once the store refuses to be read there is nothing to choose or keep.
	const [unread, setUnread] = useState(false);
	const usable = kept?.taken && !unread ? kept : undefined;
	const values = usable?.values ?? [];
	const trouble = keptNotice ?? (kept && !kept.taken ? kept.notice : undefined);
	const only = values.length === 1 && (typeof keepAs !== "string" || sameName(keepAs, values[0].label)) ? values[0].id : undefined;
	const chosen = values.find(({ id }) => id === (choice ? choice.id : only));
	const typing = chosen === undefined && (choice !== undefined || values.length === 0);
	const chosenLabel = chosen?.label;
	useEffect(() => onChosen?.(chosenLabel), [onChosen, chosenLabel]);
	const send = (secret: GivenSecret) => {
		setKeptNotice(undefined);
		void Promise.resolve(give(secret)).then((outcome) => {
			if (!outcome || outcome.taken || !keptFailed(outcome)) return;
			// The field is open for typing whatever became of the kept one.
			setKeptNotice(outcome.notice);
			if (outcome.notice.reason === "hosting.kept_store") setUnread(true);
			choose({});
		});
	};
	return (
		<form
			className="flex flex-col gap-1.5"
			onSubmit={(event) => {
				event.preventDefault();
				event.stopPropagation();
				if (chosen) {
					if (!off && ready) send({ project: chosen.project, entry: chosen.id });
					return;
				}
				const value = box.current?.value ?? "";
				if (off || !ready || value === "" || secretValueProblem(value) !== undefined) return;
				const name = typeof keepAs === "function" ? keepAs() : keepLabel.current?.value ?? "";
				if (keep && usable && (secretLabelProblem(name) || name.trim() === value)) {
					setKeptNotice({ reason: "hosting.kept_label" });
					return;
				}
				// Clear the box before handing the value to the submitter.
				if (box.current) box.current.value = "";
				setTyped({ filled: false });
				send(keep && usable ? { project: usable.project, value, keep: name.trim() } : value);
			}}
		>
			{values.length > 0 && (
				<FormField label={label}>
					<KeptPicker values={values} chosen={chosen} typing={typing} off={off} choose={(id) => {
						setKeptNotice(undefined);
						// A box that comes back is empty.
						if (id) setTyped({ filled: false });
						choose({ id });
					}} />
				</FormField>
			)}
			{trouble && <p className="m-0" role="status">{noticeText(trouble)}</p>}
			{typing && <><FormField label={values.length > 0 ? t("team.secret.value") : label}>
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
						// What is kept can be read after typing began: the box stays.
						if (!choice) choose({});
						setTyped({ filled: value !== "", problem: value === "" ? undefined : secretValueProblem(value) });
					}}
				/>
			</FormField>
			{problem !== undefined && (
				<p className="m-0 text-muted-foreground">{t(VALUE_PROBLEM[problem])}</p>
			)}
			{usable && keepAs !== undefined && (
				<label className="flex items-start gap-2">
					<input type="checkbox" className="mt-0.5 shrink-0" checked={keep} disabled={off} onChange={(event) => setKeep(event.target.checked)} />
					{t("team.secret.keep")}
				</label>
			)}
			{usable && keep && typeof keepAs === "string" && (
				<FormField label={t("common.name")} description={t("team.secret.nameShown")}>
					<Input ref={keepLabel} defaultValue={keepAs} disabled={off} autoComplete="off" />
				</FormField>
			)}</>}
			{server && usable && (!typing || keep) && (
				<p className="m-0 text-muted-foreground [overflow-wrap:anywhere]">
					{t("team.secret.keptForServer", { project: projectName(usable.project), login: server.login, server: server.name })}
				</p>
			)}
			<div className="@container flex flex-wrap gap-1.5">
				<Button
					type="submit"
					size="xs"
					wrap={!giveText}
					className="text-[length:inherit] leading-[inherit]"
					disabled={off || !ready || (!chosen && (!typing || !typed.filled || problem !== undefined))}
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
