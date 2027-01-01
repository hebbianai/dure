// Settings › Privacy › Kept passwords and keys (#4625): what the person keeps
// on this computer for each project. No value ever comes back here.
import { useCallback, useEffect, useRef, useState } from "react";
import { FormField } from "@/components/common/FormField";
import { FlatRow } from "@/components/settings/FlatRow";
import { useLocalProjects } from "@/components/settings/useLocalProjects";
import { lastGiven } from "@/components/team/KeptValues";
import { untilTime } from "@/components/team/SecretLifetime";
import { SecretForm } from "@/components/team/SecretForm";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { Button } from "@/components/ui/button";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { Input } from "@/components/ui/input";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import { t } from "@/lib/i18n";
import { keepsSecretsHere } from "@/lib/ipc/backendWorkspace";
import { addKept, forgetKept, keptValues, onKeptValuesChanged, replaceKept } from "@/lib/ipc/keptValues";
import { useServerName } from "@/lib/team/keptOfProject";
import { projectName } from "@/lib/team/projectDecisions";
import type { GivenSecret, KeptValue, TeamNotice, TeamOutcome } from "@/lib/team/teamModel";

/** What is open in place of a row's buttons, or under the list. */
type Open = { on: "add" } | { on: "replace" | "forget"; id: string };

const typed = (secret: GivenSecret) => (typeof secret === "string" ? secret : "");

export function KeptValuesSection() {
	const serverName = useServerName();
	const [offered, setOffered] = useState(false);
	const [values, setValues] = useState<readonly KeptValue[]>([]);
	const [notice, setNotice] = useState<TeamNotice>();
	const [forgotten, setForgotten] = useState(false);
	const [open, setOpen] = useState<Open>();
	const [changing, setChanging] = useState<readonly string[]>([]);
	const latest = useRef(0);
	const read = useCallback(async () => {
		const revision = ++latest.current;
		const answer = await keptValues();
		if (revision !== latest.current) return;
		if (answer.taken) setValues(answer.values);
		else setNotice(answer.notice);
	}, []);
	useEffect(() => {
		const unlisten = onKeptValuesChanged(read);
		void unlisten.then(read, read);
		void keepsSecretsHere().then(setOffered);
		return () => { void unlisten.then((stop) => stop(), () => {}); };
	}, [read]);
	// The store drops a pending removal once every possible use has expired.
	useEffect(() => {
		const now = Date.now();
		const first = Math.min(...values.flatMap(({ pendingUntilMs }) => pendingUntilMs && pendingUntilMs > now ? [pendingUntilMs] : []));
		if (!Number.isFinite(first)) return;
		const timer = window.setTimeout(() => void read(), first - now + 100);
		return () => window.clearTimeout(timer);
	}, [read, values]);
	const change = async (id: string, request: () => Promise<TeamOutcome<{ left?: number }>>, forgets = false) => {
		setChanging((rows) => [...rows, id]);
		setNotice(undefined);
		setForgotten(false);
		const outcome = await request();
		setChanging((rows) => rows.filter((row) => row !== id));
		if (outcome.taken) {
			setOpen((current) => current && (current.on === "add" ? "add" : current.id) === id ? undefined : current);
			setForgotten(forgets && outcome.left === 0);
		} else setNotice(outcome.notice);
		void read();
	};
	// What was kept can still be forgotten once the backend is an older one.
	if (!offered && values.length === 0) return null;
	const row = (value: KeptValue) => {
		const { id, label, project, server, pendingUntilMs, removing } = value;
		const computer = server ? serverName(server) : value.computer;
		const busy = changing.includes(id);
		if (!removing && open?.on === "forget" && open.id === id)
			return (
				<InlineConfirmRow
					question={computer ? t("settings.privacy.kept.forgetServer", { label, computer }) : t("settings.privacy.kept.forgetConfirm", { label })}
					confirmLabel={t("settings.privacy.kept.forget")}
					wholeQuestion
					busy={busy}
					onConfirm={() => void change(id, () => forgetKept(id), true)}
					onCancel={() => setOpen(undefined)}
				/>
			);
		const place = server && computer ? t("settings.privacy.kept.loginOnServer", { login: server.user, server: computer })
			: computer ?? t("common.backend.thisComputer");
		const pending = pendingUntilMs && computer ? t("settings.privacy.kept.pending", {
			server: computer, time: untilTime(pendingUntilMs),
		}) : undefined;
		const status = removing && !value.localDeleted ? t("settings.privacy.kept.notRemoved") : lastGiven(value);
		const retry = !(value.profileGone && value.localDeleted) && (
			<Button size="xs" variant="outline" disabled={busy} onClick={() => void change(id, () => forgetKept(id), true)}>
				{t(pending && value.localDeleted ? "team.secret.takeBack" : "common.retry")}
			</Button>
		);
		return (
			<>
				<FlatRow title={label} desc={[projectName(project), place, status].join(" · ")}>
					{removing ? !pending && retry : (
						<div className="flex gap-1.5">
							{(offered || computer) && <Button size="xs" variant="outline" disabled={busy} onClick={() => setOpen({ on: "replace", id })}>
								{t("settings.privacy.kept.replace")}
							</Button>}
							<Button size="xs" variant="outline" disabled={busy} onClick={() => setOpen({ on: "forget", id })}>
								{t("settings.privacy.kept.forget")}
							</Button>
						</div>
					)}
				</FlatRow>
				{pending && (
					<div className="flex items-center justify-between gap-2">
						<p className="m-0 text-status-warn" role="status">{pending}</p>
						{retry}
					</div>
				)}
				{!removing && open?.on === "replace" && open.id === id && (
					<SecretForm
						label={t("team.secret.value")}
						off={busy}
						giveText={t("settings.privacy.kept.replace")}
						give={(secret) => void change(id, () => replaceKept(id, typed(secret)))}
						cancel={() => setOpen(undefined)}
						cancelText={t("common.cancel")}
					/>
				)}
			</>
		);
	};
	return (
		<section className="flex w-full flex-col gap-4 border-t border-border py-6">
			<FlatRow title={t("settings.privacy.kept.title")} desc={t("settings.privacy.kept.desc")}>
				{offered && open?.on !== "add" && (
					<Button size="xs" variant="outline" disabled={changing.includes("add")} onClick={() => setOpen({ on: "add" })}>{t("common.add")}</Button>
				)}
			</FlatRow>
			{open?.on === "add" && <AddKept busy={changing.includes("add")} cancel={() => setOpen(undefined)} add={(...kept) => void change("add", () => addKept(...kept))} />}
			{values.length > 0 && (
				<ul className="m-0 flex list-none flex-col gap-4 p-0 [overflow-wrap:anywhere]">
					{values.map((value) => <li key={value.id} className="flex flex-col gap-2 text-xs">{row(value)}</li>)}
				</ul>
			)}
			{forgotten && <p className="m-0 text-xs text-muted-foreground" role="status">{t("settings.privacy.kept.forgotten")}</p>}
			{notice && <div className="text-xs"><TeamInlineNotice notice={notice} /></div>}
		</section>
	);
}

function AddKept({ busy, add, cancel }: {
	busy: boolean;
	add: (folder: string, label: string, value: string) => void;
	cancel: () => void;
}) {
	const projects = useLocalProjects();
	const [folder, setFolder] = useState(projects[0]?.path ?? "");
	const [named, setNamed] = useState(false);
	const label = useRef<HTMLInputElement>(null);
	return (
		<div className="flex max-w-sm flex-col gap-3 text-xs">
			<FormField label={t("settings.privacy.kept.project")}>
				<SelectField value={folder} disabled={busy} onValueChange={setFolder}>
					{projects.map(({ id, name, path }) => <SelectOption key={id} value={path}>{name}</SelectOption>)}
				</SelectField>
			</FormField>
			<FormField label={t("common.name")} description={t("team.secret.nameShown")}>
				<Input ref={label} disabled={busy} autoComplete="off" onChange={(event) => setNamed(event.target.value.trim() !== "")} />
			</FormField>
			<SecretForm
				label={t("team.secret.value")}
				off={busy}
				ready={named && folder !== ""}
				giveText={t("settings.privacy.kept.save")}
				give={(secret) => { add(folder, label.current?.value ?? "", typed(secret)); }}
				cancel={cancel}
				cancelText={t("common.cancel")}
			/>
		</div>
	);
}
