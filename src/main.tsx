import "@/lib/platform/installNativeWebviewDiagnostics";
import { bootstrapClientStorage } from "@/lib/persistence/clientStorage";
import { markMissingBackdropBlur } from "@/lib/theme/backdropBlur";

void markMissingBackdropBlur();

export const appMainReady: Promise<void> = bootstrapClientStorage()
	.then(async () => {
		await import("./appMain");
	})
	.catch(async (error: unknown) => {
		console.error("[main] client storage bootstrap failed", error);
		const [
			{ default: React },
			{ default: ReactDOM },
			{ RenderFailure },
			{ WindowContentPainted },
		] = await Promise.all([
			import("react"),
			import("@/lib/platform/reactDomClient"),
			import("./components/AppErrorBoundary"),
			import("./components/workspace/WindowContentPainted"),
		]);
		const container = document.getElementById("root");
		if (container) {
			ReactDOM.createRoot(container).render(
				React.createElement(
					React.Fragment,
					null,
					React.createElement(RenderFailure, {
						boundary: "entry",
						error,
						surface: "main",
					}),
					React.createElement(WindowContentPainted),
				),
			);
		}
	});
