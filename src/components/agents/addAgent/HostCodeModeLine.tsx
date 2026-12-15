import { KeepWhole } from "@/components/common/KeepWhole";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import type { HostLaunchFeatureLine } from "@/lib/settings/backendLaunchFeatures";

/** What the New agent dialog says of Code Mode for a terminal agent a Host's
 * backend starts (#2263): that backend's own setting applies, not this
 * computer's. When it is on here and off there, the line offers to turn it
 * on there. */
export function HostCodeModeLine({
	host,
	line,
	writing,
	writeFailed,
	turnOn,
}: {
	host: string;
	line: HostLaunchFeatureLine;
	writing: boolean;
	writeFailed: boolean;
	turnOn(): void;
}) {
	return (
		<div
			className="flex flex-wrap items-center gap-x-2 gap-y-1 text-meta leading-4 text-muted-foreground"
			data-host-code-mode={line}
		>
			<span className="break-words">
				<KeepWhole
					text={t(`agents.hostBackend.codeMode.${line}`, { host })}
					name={host}
				/>
			</span>
			{line === "off" && (
				<>
					<Button
						type="button"
						variant="ghost"
						size="xs"
						className="text-meta"
						aria-busy={writing}
						disabled={writing}
						onClick={turnOn}
					>
						{t(
							writing
								? "agents.hostBackend.codeMode.turningOn"
								: "agents.hostBackend.codeMode.turnOn",
						)}
					</Button>
					{/* A change whose answer was lost shows as what the backend
				    holds instead. */}
					{writeFailed && (
						<span role="status" className="basis-full text-destructive">
							<KeepWhole
								text={t("agents.hostBackend.codeMode.turnOnFailed", { host })}
								name={host}
							/>
						</span>
					)}
				</>
			)}
		</div>
	);
}
