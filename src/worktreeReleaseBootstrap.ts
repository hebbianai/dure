export {};

async function bootstrap(): Promise<void> {
	const { bootstrapClientStorage } = await import(
		"@/lib/persistence/clientStorage"
	);
	await bootstrapClientStorage();
	const { worktreeReleaseProfile } = await import(
		"@/lib/platform/worktreeReleaseProfile"
	);
	const profile = worktreeReleaseProfile();
	if (profile) {
		const { readWorktreePresentation, completeWorktreePresentation } =
			await import("@/lib/ipc/persistence");
		const { importFirstWorktreePresentation } = await import(
			"@/lib/persistence/worktreePresentationTransfer"
		);
		const { PERSIST_VERSION } = await import(
			"@/lib/persistence/durableAppStoreName"
		);
		const {
			parseWorktreePresentationEnvelope,
			readWorktreePresentationEnvelope,
		} = await import("@/lib/persistence/worktreePresentationEnvelope");
		await importFirstWorktreePresentation(
			profile,
			async () => {
				const read = await readWorktreePresentation();
				const envelope = await readWorktreePresentationEnvelope(
					parseWorktreePresentationEnvelope(read.envelope),
					profile,
				);
				return read.imported ? null : envelope;
			},
			PERSIST_VERSION,
		);
		await completeWorktreePresentation();
	}
	const main = await import("./main");
	await main.appMainReady;
}

void bootstrap().catch(async (error: unknown) => {
	const [{ default: React }, { default: ReactDOM }, { RenderFailure }] =
		await Promise.all([
			import("react"),
			import("@/lib/platform/reactDomClient"),
			import("./components/AppErrorBoundary"),
		]);
	const container = document.getElementById("root");
	if (container)
		ReactDOM.createRoot(container).render(
			React.createElement(RenderFailure, {
				boundary: "entry",
				error,
				surface: "main",
			}),
		);
});
