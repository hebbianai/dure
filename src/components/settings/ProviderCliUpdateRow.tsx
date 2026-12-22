import { RefreshCw } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { ExternalTextLink } from "@/components/common/ExternalTextLink";
import { ProviderCliUpdateFeedback } from "@/components/settings/ProviderCliUpdateFeedback";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { runShell } from "@/lib/ipc/process";
import { providerExecutable } from "@/lib/agents/providerPreflight";
import { t } from "@/lib/i18n";
import { type ProviderPreflight, providerPreflight } from "@/lib/ipc";
import {
	type ProviderCliUpdateRunResult,
	providerCliUpdateException,
	runProviderCliUpdate,
} from "@/lib/updates/providerCliUpdateRun";
import {
	evaluateProviderCliUpdate,
	refreshProviderCliUpdateNotice,
	type ProviderCliUpdate,
} from "@/lib/updates/providerCliUpdateSource";
import type { Provider } from "@/types";

interface ProviderCliUpdateRowProps {
	provider: Provider;
	preflight: ProviderPreflight;
	/** Re-probe the page-owned preflight so the version badge stays current. */
	refreshPreflight: (provider: Provider) => Promise<void>;
}

function probeProvider(provider: Provider): Promise<ProviderPreflight> {
	return providerPreflight({
		provider,
		command: providerExecutable(provider),
		cwd: "/",
	});
}

/** The one mutating action on the otherwise read-only Providers page —
 * the provider update command runs
 * only when a fresh detection still matches what the user is looking at. */
export function ProviderCliUpdateRow({
	provider,
	preflight,
	refreshPreflight,
}: ProviderCliUpdateRowProps) {
	const [update, setUpdate] = useState<ProviderCliUpdate | null>(null);
	const [running, setRunning] = useState(false);
	const [result, setResult] = useState<ProviderCliUpdateRunResult | null>(null);
	useEffect(() => {
		setResult(null);
	}, [provider]);

	useEffect(() => {
		let stale = false;
		setUpdate(null);
		void evaluateProviderCliUpdate(provider, preflight).then((value) => {
			if (!stale) setUpdate(value);
		});
		return () => {
			stale = true;
		};
	}, [provider, preflight]);

	const run = useCallback(async () => {
		if (!update?.plan || running) return;
		setRunning(true);
		setResult(null);
		try {
			const outcome = await runProviderCliUpdate(
				provider,
				update.plan.command,
				{
					preflight: probeProvider,
					evaluate: evaluateProviderCliUpdate,
					runCommand: runShell,
				},
			);
			setResult(outcome);
			if (outcome.kind === "plan_changed") {
				setUpdate(outcome.fresh);
			}
			const updateResolved =
				outcome.kind === "updated" ||
				outcome.kind === "updated_with_warning" ||
				(outcome.kind === "plan_changed" && !outcome.fresh);
			if (updateResolved) {
				// Refresh both projections from their existing authorities: this page's
				// exact preflight and the aggregate maintenance notice's full probe.
				await refreshPreflight(provider);
				await refreshProviderCliUpdateNotice();
			}
		} catch (error) {
			setResult(providerCliUpdateException(error));
		} finally {
			setRunning(false);
		}
	}, [provider, update, running, refreshPreflight]);

	if (
		!update &&
		result?.kind !== "command_failed" &&
		result?.kind !== "updated_with_warning"
	)
		return null;

	return (
		<div className="flex flex-col gap-1 pt-2">
			{update?.plan ? (
				<div className="flex flex-wrap items-center gap-2">
					<Badge size="sm" variant="secondary" className="font-mono">
						{update.installedVersion} → {update.latestVersion}
					</Badge>
					<code className="text-meta text-muted-foreground">
						{update.plan.command}
					</code>
					{/* The page's one call to action, so it is filled. While it runs it
					    stays legible — a dimmed disabled control read as gone (owner
					    report 2026-10-17); `run` already ignores a second press. */}
					<Button
						size="sm"
						className="h-8 shrink-0 aria-busy:pointer-events-none"
						aria-busy={running}
						aria-disabled={running}
						onClick={() => void run()}
					>
						{running ? (
							<DureLoader decorative />
						) : (
							<RefreshCw className="size-3" />
						)}
						{running ? t("common.updating") : t("common.update")}
					</Button>
				</div>
			) : update ? (
				<p className="max-w-[600px] text-xs text-muted-foreground">
					{t("settings.providers.cliUpdate.unknownChannel", {
						version: update.latestVersion,
					})}{" "}
					<ExternalTextLink href={update.docsUrl}>
						{update.docsUrl}
					</ExternalTextLink>
					{update.resolvedPath && (
						<>
							{" "}
							<code className="text-meta">{update.resolvedPath}</code>
						</>
					)}
				</p>
			) : null}
			{result?.kind === "unchanged" && (
				<p className="max-w-[600px] text-xs text-muted-foreground">
					{t("settings.providers.cliUpdate.unchanged", {
						version: result.version,
					})}{" "}
					{result.resolvedPath && (
						<code className="text-meta">{result.resolvedPath}</code>
					)}
				</p>
			)}
			{result && <ProviderCliUpdateFeedback result={result} />}
			{result?.kind === "plan_changed" && (
				<p className="max-w-[600px] text-xs text-muted-foreground">
					{t("settings.providers.cliUpdate.planChanged")}
				</p>
			)}
		</div>
	);
}
