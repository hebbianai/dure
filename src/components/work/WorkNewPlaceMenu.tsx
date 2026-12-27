import { type KeyboardEvent, type ReactNode, useEffect, useRef, useState } from "react";
import {
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuRadioGroup,
	DropdownMenuRadioItem,
	DropdownMenuSeparator,
	DropdownMenuSub,
	DropdownMenuSubContent,
	DropdownMenuSubTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import {
	readRepoBranchState,
	type RepoBranchState,
} from "@/lib/agents/repoBranchLoad";
import { listOf, t } from "@/lib/i18n";
import { worktreeName } from "@/lib/work/newAgentCheckout";
import type { NewAgentCheckout } from "@/lib/work/newAgentDraft";
import type { Project, SshHostConfig } from "@/types";

/** From this many choices on, a list has a field that narrows it. */
const FILTER_FROM = 8;
const EXISTING = "at:";
const BRANCH = "from:";

/** The repository's branches and worktrees, read each time the menu opens. */
function useRepoBranches(folder: Project, hosts: readonly SshHostConfig[]) {
	const [request, setRequest] = useState(0);
	const [read, setRead] = useState<{ state?: RepoBranchState; failed?: true }>({});
	const current = useRef({ folder, hosts });
	current.current = { folder, hosts };
	useEffect(() => {
		let left = false;
		setRead({});
		readRepoBranchState(current.current.folder, current.current.hosts).then(
			(state) => !left && setRead({ state }),
			() => !left && setRead({ failed: true }),
		);
		return () => {
			left = true;
		};
	}, [folder.id, folder.path, request]);
	return { ...read, retry: () => setRequest((value) => value + 1) };
}

/** Where a new agent works in its folder's repository, and the branch a new
 * worktree starts from. */
export function WorkNewPlaceMenu({
	folder,
	hosts,
	checkout,
	agentsIn,
	onChange,
}: {
	folder: Project;
	hosts: readonly SshHostConfig[];
	checkout: NewAgentCheckout;
	/** The names of the agents that already work in a folder. */
	agentsIn(path: string): readonly string[];
	onChange(checkout: NewAgentCheckout): void;
}) {
	const repo = useRepoBranches(folder, hosts);
	const worktrees = (repo.state?.worktrees ?? []).filter(
		({ path, isMain }) => !isMain && path !== folder.path,
	);
	const currentBranch = repo.state?.worktrees.find(({ path }) => path === folder.path)?.branch;
	const status = repo.failed ? (
		<DropdownMenuItem
			onSelect={(event) => {
				event.preventDefault();
				// This row goes while the lists are read; the keyboard stays in the menu.
				(event.currentTarget as HTMLElement)
					.closest('[role="menu"]')
					?.querySelector<HTMLElement>('[role="menuitemradio"]')
					?.focus();
				repo.retry();
			}}
		>
			<span className="flex flex-col whitespace-normal">
				<span role="status" className="text-muted-foreground">
					{t("work.new.checkoutsUnreadable")}
				</span>
				<span>{t("common.retry")}</span>
			</span>
		</DropdownMenuItem>
	) : !repo.state ? (
		<p role="status" className="px-2 py-1 text-xs text-muted-foreground">
			{t("common.loading")}
		</p>
	) : undefined;
	return (
		<>
			<PlaceChoice
				label={t("work.new.worksIn")}
				display={
					checkout.kind === "new"
						? t("work.new.newWorktree")
						: checkout.kind === "own"
							? t("work.new.ownCheckout")
							: worktreeName(checkout)
				}
				value={checkout.kind === "existing" ? EXISTING + checkout.path : checkout.kind}
				usual={[
					{
						value: "new",
						label: t("work.new.newWorktree"),
						description: t("work.new.newWorktreeDescription"),
					},
					{
						value: "own",
						label: t("work.new.ownCheckout"),
						description: t("work.new.ownCheckoutDescription"),
						detail: folder.path,
						agents: agentsIn(folder.path),
					},
				]}
				listLabel={t("work.new.existingWorktrees")}
				list={worktrees.map((worktree) => ({
					value: EXISTING + worktree.path,
					label: worktreeName(worktree),
					detail: worktree.path,
					agents: agentsIn(worktree.path),
				}))}
				status={status}
				onChange={(value) => {
					if (value === "new" || value === "own") return onChange({ kind: value });
					const worktree = worktrees.find(({ path }) => EXISTING + path === value);
					if (worktree)
						onChange({ kind: "existing", path: worktree.path, branch: worktree.branch });
				}}
			/>
			{checkout.kind === "new" && (
				<PlaceChoice
					label={t("work.new.startsFrom")}
					display={checkout.baseBranch ?? t("work.new.currentCommit")}
					value={checkout.baseBranch ? BRANCH + checkout.baseBranch : ""}
					usual={[{ value: "", label: t("work.new.currentCommit"), detail: currentBranch }]}
					listLabel={t("work.new.branches")}
					list={(repo.state?.branches ?? []).map(({ name }) => ({
						value: BRANCH + name,
						label: name,
					}))}
					status={status}
					onChange={(value) =>
						onChange(
							value ? { kind: "new", baseBranch: value.slice(BRANCH.length) } : { kind: "new" },
						)
					}
				/>
			)}
		</>
	);
}

interface PlaceOption {
	value: string;
	label: string;
	description?: string;
	detail?: string;
	/** Who works there already. */
	agents?: readonly string[];
}

/** The usual choices, then the repository's own, which can be hundreds. */
function PlaceChoice({
	label,
	display,
	value,
	usual,
	listLabel,
	list,
	status,
	onChange,
}: {
	label: string;
	display: string;
	value: string;
	usual: readonly PlaceOption[];
	listLabel: string;
	list: readonly PlaceOption[];
	status: ReactNode;
	onChange(value: string): void;
}) {
	const [query, setQuery] = useState("");
	const filter = useRef<HTMLInputElement>(null);
	const items = useRef<HTMLDivElement>(null);
	const filtered = list.length >= FILTER_FROM;
	const words = query.trim().toLowerCase();
	const matches = words
		? list.filter((option) =>
				[option.label, option.detail, ...(option.agents ?? [])].some((text) => text?.toLowerCase().includes(words)),
			)
		: list;
	// The menu's own first-letter search can't tell `agent/…` names apart.
	const typeInFilter = (event: KeyboardEvent) => {
		if (!filtered || event.target === filter.current) return;
		if (event.key.length !== 1 || event.key === " ") return;
		if (event.metaKey || event.ctrlKey || event.altKey) return;
		event.stopPropagation();
		filter.current?.focus();
	};
	return (
		<DropdownMenuSub onOpenChange={() => setQuery("")}>
			<DropdownMenuSubTrigger>
				<span className="flex-1 whitespace-nowrap">{label}</span>
				<span className="ml-3 min-w-0 max-w-52 text-right whitespace-normal text-muted-foreground [overflow-wrap:anywhere]">
					{display}
				</span>
			</DropdownMenuSubTrigger>
			<DropdownMenuSubContent
				className="flex max-h-[min(24rem,var(--radix-dropdown-menu-content-available-height))] w-72 max-w-[calc(100vw-2rem)] flex-col"
				onKeyDownCapture={typeInFilter}
			>
				<DropdownMenuRadioGroup
					value={value}
					onValueChange={onChange}
					className="flex min-h-0 flex-col overflow-y-auto *:shrink-0"
				>
					{usual.map((option) => (
						<PlaceItem key={option.value} option={option} />
					))}
					{(status || list.length > 0) && <DropdownMenuSeparator />}
					{status}
					{list.length > 0 && (
						<>
							<DropdownMenuLabel>{listLabel}</DropdownMenuLabel>
							{filtered && (
								<div className="px-1 pb-1">
									<Input
										ref={filter}
										className="h-7"
										aria-label={t("work.new.filter")}
										placeholder={t("work.new.filter")}
										autoComplete="off"
										spellCheck={false}
										value={query}
										onChange={(event) => setQuery(event.target.value)}
										onKeyDown={(event) => {
											if (event.key === "Escape") return;
											// The menu would take letters and arrows as its own.
											event.stopPropagation();
											if (event.nativeEvent.isComposing) return;
											if (event.key !== "ArrowDown" && event.key !== "Enter") return;
											event.preventDefault();
											items.current
												?.querySelector<HTMLElement>('[role="menuitemradio"]')
												?.focus();
										}}
									/>
								</div>
							)}
							<div
								ref={items}
								className={filtered ? "min-h-24 shrink! overflow-y-auto" : undefined}
							>
								{matches.map((option) => (
									<PlaceItem key={option.value} option={option} />
								))}
								{matches.length === 0 && (
									<p role="status" className="px-2 py-1 text-xs text-muted-foreground">
										{t("common.noMatches")}
									</p>
								)}
							</div>
						</>
					)}
				</DropdownMenuRadioGroup>
			</DropdownMenuSubContent>
		</DropdownMenuSub>
	);
}

function PlaceItem({ option }: { option: PlaceOption }) {
	const agents = option.agents ?? [];
	const hasSubtext = Boolean(
		option.description || option.detail || agents.length > 0,
	);
	return (
		<DropdownMenuRadioItem
			value={option.value}
			className={hasSubtext ? "items-start" : undefined}
		>
			<span className="flex min-w-0 flex-col whitespace-normal [overflow-wrap:anywhere]">
				<span>{option.label}</span>
				{option.description && (
					<span className="text-meta text-muted-foreground">
						{option.description}
					</span>
				)}
				{option.detail && (
					<span className="text-meta text-muted-foreground">{option.detail}</span>
				)}
				{agents.length > 0 && (
					<span className="text-meta text-muted-foreground">
						{agents.length === 1
							? t("work.new.agentWorksHere", { name: agents[0]! })
							: t("work.new.agentsWorkHere", { names: listOf(agents) })}
					</span>
				)}
			</span>
		</DropdownMenuRadioItem>
	);
}
