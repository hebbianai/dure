import { HostNameText } from "@/components/ssh/HostNameText";
import { t } from "@/lib/i18n";
import { splitAroundPlaceholder } from "@/lib/settings/mobilePairing";
import type { SshHostConfig } from "@/types";

/** The parts of the steps that pair a phone, with this computer or with a
 *  server (#2247). */

/** 시안의 "1/2" — 단계 수를 세는 줄. */
export function StepCounter({ index, total }: { index: number; total: number }) {
	return (
		<span className="text-xs font-medium text-muted-foreground">
			{t("settings.mobile.step.counter", { index, total })}
		</span>
	);
}

/** 번호가 붙은 한 단계. 원은 24px, 본문은 15/22 — 시안의 값 그대로. */
export function Step({ index, children }: { index: number; children: React.ReactNode }) {
	return (
		<li className="flex w-full items-start gap-3.5">
			<span className="grid size-6 shrink-0 place-items-center rounded-full border border-border text-[12.5px] font-semibold text-foreground shadow-xs">
				{index}
			</span>
			<div className="flex min-w-0 flex-1 flex-col gap-2.5 pt-0.5 text-[15px] leading-[22px] text-foreground">
				{children}
			</div>
		</li>
	);
}

/** Saved SSH hosts, including those with a backend of their own. */
export function PairingServers({
	hosts,
	excluded,
	onChange,
}: {
	hosts: readonly SshHostConfig[];
	excluded: ReadonlySet<string>;
	onChange: (excluded: ReadonlySet<string>) => void;
}) {
	const names = hosts.map(({ name, host }) => name.trim() || host);
	const counts = new Map<string, number>();
	for (const name of names) counts.set(name, (counts.get(name) ?? 0) + 1);
	return (
		<fieldset className="flex min-w-0 flex-col gap-2 text-sm">
			<legend className="mb-2.5">{t("settings.mobile.pair.servers")}</legend>
			{hosts.map(({ id, host, user }, index) => (
				<label key={id} className="flex min-w-0 items-start gap-2">
					<input
						type="checkbox"
						className="mt-0.5 size-3.5 shrink-0 accent-foreground"
						checked={!excluded.has(id)}
						onChange={(event) => {
							const next = new Set(excluded);
							if (event.target.checked) next.delete(id);
							else next.add(id);
							onChange(next);
						}}
					/>
					<HostNameText
						text={counts.get(names[index]) === 1 ? names[index] : `${names[index]} ${user}@${host}`}
					/>
				</label>
			))}
		</fieldset>
	);
}

/** A quiet sentence with one action where it says `{link}`. */
export function SentenceWithLink({
	sentence,
	link,
	onClick,
}: {
	sentence: string;
	link: string;
	onClick: () => void;
}) {
	const { before, after } = splitAroundPlaceholder(sentence);
	return (
		<p className="text-xs text-muted-foreground">
			{before}
			<button
				type="button"
				onClick={onClick}
				className="font-medium text-muted-foreground underline underline-offset-4"
			>
				{link}
			</button>
			{after}
		</p>
	);
}
