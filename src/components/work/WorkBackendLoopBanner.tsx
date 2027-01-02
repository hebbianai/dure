import { type ComponentType, useEffect, useState } from "react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { useWorkBackendLoopNotice } from "@/components/work/useWorkBackendLoopNotice";
import { t } from "@/lib/i18n";
import type { ErrorIncident } from "@/lib/platform/errorIncident";
import { buildBackendLoopErrorIncident } from "@/lib/work/backendLoopNotice";

type ErrorReportDialogComponent = ComponentType<{
	incident: ErrorIncident;
	open: boolean;
	onOpenChange: (open: boolean) => void;
}>;

/** Quiet strip at the top of Work when a backend background loop keeps
 * panicking past its longest retry delay (#5641). Explains in plain language
 * what is not working, disappears automatically once the loop recovers, and
 * offers one button to preview and send a redacted error report. */
export function WorkBackendLoopBanner() {
	const { notice, message, appVersion, dismiss } = useWorkBackendLoopNotice();

	const [reportDialog, setReportDialog] =
		useState<ErrorReportDialogComponent | null>(null);
	const [reportIncident, setReportIncident] = useState<ErrorIncident | null>(
		null,
	);
	const [reportLoading, setReportLoading] = useState(false);
	const [reportLoadError, setReportLoadError] = useState<string | null>(null);

	useEffect(() => {
		if (!notice) setReportLoadError(null);
	}, [notice]);

	const openReport = async () => {
		if (!notice) return;
		setReportLoadError(null);
		setReportLoading(true);
		try {
			const incident = buildBackendLoopErrorIncident(notice.issues, appVersion);
			if (!reportDialog) {
				const module = await import("@/components/ErrorReportDialog");
				setReportDialog(() => module.ErrorReportDialog);
			}
			setReportIncident(incident);
		} catch (loadError) {
			setReportLoadError(
				t("app.renderFailure.reportLoadFailed", {
					error:
						loadError instanceof Error ? loadError.message : String(loadError),
				}),
			);
		} finally {
			setReportLoading(false);
		}
	};

	const ReportDialog = reportDialog;
	if (!notice && !reportIncident) return null;

	return (
		<>
			{notice && message && (
				<div
					data-slot="work-backend-loop-banner"
					className="@container/notices shrink-0"
				>
					<Alert
						tone="warn"
						surface="strip"
						role="status"
						className="bg-surface-subtle/60 px-3.5 py-2 text-xs"
						action={
							<Button
								type="button"
								size="xs"
								variant="outline"
								data-action="report-backend-loop"
								disabled={reportLoading}
								onClick={() => void openReport()}
							>
								{t("app.renderFailure.reportError")}
							</Button>
						}
						dismiss={{
							label: t("common.close"),
							onClick: () => {
								dismiss();
								setReportLoadError(null);
							},
						}}
					>
						{message}
					</Alert>
					{reportLoadError && (
						<p
							role="alert"
							className="border-b border-glass-hairline px-3.5 py-1.5 text-meta text-destructive"
						>
							{reportLoadError}
						</p>
					)}
				</div>
			)}
			{ReportDialog && reportIncident && (
				<ReportDialog
					incident={reportIncident}
					open
					onOpenChange={(open) => {
						if (!open) setReportIncident(null);
					}}
				/>
			)}
		</>
	);
}
