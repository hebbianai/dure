import { afterEach, expect, test, vi } from "vitest";
import { startMainWindowGlobalServices } from "@/lib/workspace/mainWindowGlobalServices";

afterEach(() => vi.restoreAllMocks());

const serviceNames = [
	"attention",
	"app-icon-badge",
	"work-time-stats",
	"runtime-projection",
	"managed-agent-semantic",
	"runtime-changes",
	"provider-conversation-metadata",
	"manager-link-sync",
	"notification-activation",
	"discovery-state-gc",
	"low-disk-worktrees",
	"registry",
] as const;

type ServiceName = (typeof serviceNames)[number];

function lifecycleFixture(failedStart?: ServiceName) {
	const listeners = new Set<() => void>();
	const received: string[] = [];
	const stopped: string[] = [];
	const startFailure = new Error("service installation failed");
	const stopFailures = new Map<ServiceName, Error>();
	const install = (name: ServiceName) => {
		if (name === failedStart) throw startFailure;
		const listener = () => received.push(name);
		listeners.add(listener);
		return () => {
			stopped.push(name);
			const failure = stopFailures.get(name);
			if (failure) throw failure;
			listeners.delete(listener);
		};
	};
	return {
		startFailure,
		stopFailures,
		stopped,
		publish: () => {
			received.length = 0;
			for (const listener of listeners) listener();
			return [...received];
		},
		services: {
			installAttentionNotifier: () => install("attention"),
			installAppIconBadge: () => install("app-icon-badge"),
			installWorkTimeStats: () => install("work-time-stats"),
			installRuntimeProjectionReconciler: () => ({
				request: vi.fn(),
				stop: install("runtime-projection"),
			}),
			installManagedAgentSemanticObserver: () =>
				install("managed-agent-semantic"),
			installRuntimeChangeWatch: () => install("runtime-changes"),
			installProviderConversationMetadata: () =>
				install("provider-conversation-metadata"),
			installManagerLinkSync: () => install("manager-link-sync"),
			installNotificationActivation: () => install("notification-activation"),
			installDiscoveryStateGc: () => install("discovery-state-gc"),
			installLowDiskWorktrees: () => install("low-disk-worktrees"),
			reconcileCanonicalStops: vi.fn(async () => undefined),
			reconcileProjects: vi.fn(async () => undefined),
			startRegistry: () => install("registry"),
		},
	};
}

test.each(serviceNames)(
	"retires earlier subscriptions if %s fails to start",
	(name) => {
		const fixture = lifecycleFixture(name);
		expect(() => startMainWindowGlobalServices(fixture.services)).toThrow(
			fixture.startFailure,
		);
		expect(fixture.publish()).toEqual([]);
		expect(fixture.services.reconcileCanonicalStops).not.toHaveBeenCalled();
	},
);

test("repeated failed startup does not accumulate active subscriptions", () => {
	const fixture = lifecycleFixture("registry");
	for (let attempt = 0; attempt < 20; attempt += 1) {
		expect(() => startMainWindowGlobalServices(fixture.services)).toThrow(
			fixture.startFailure,
		);
	}
	expect(fixture.publish()).toEqual([]);
});

test.each(["attention", "managed-agent-semantic", "registry"] as const)(
	"continues retiring independent services when %s cleanup fails",
	(name) => {
		const report = vi
			.spyOn(console, "error")
			.mockImplementation(() => undefined);
		const fixture = lifecycleFixture();
		const failure = new Error(`${name} could not unsubscribe`);
		fixture.stopFailures.set(name, failure);
		const stop = startMainWindowGlobalServices(fixture.services);
		expect(fixture.publish()).toEqual(serviceNames);
		expect(stop).toThrow(failure);
		// A failed disposer can retain its own resource, but not the other services.
		expect(fixture.publish()).toEqual([name]);
		expect(report).toHaveBeenCalledWith(
			"[main-window services] cleanup failed",
			failure,
		);
		stop();
		expect(fixture.stopped).toHaveLength(serviceNames.length);
	},
);

test("keeps the installation error when rollback also fails and reports every cleanup error", () => {
	const report = vi.spyOn(console, "error").mockImplementation(() => undefined);
	const fixture = lifecycleFixture("registry");
	const attentionFailure = new Error("attention cleanup failed");
	const metadataFailure = new Error("metadata cleanup failed");
	fixture.stopFailures.set("attention", attentionFailure);
	fixture.stopFailures.set("provider-conversation-metadata", metadataFailure);
	expect(() => startMainWindowGlobalServices(fixture.services)).toThrow(
		fixture.startFailure,
	);
	expect(fixture.publish()).toEqual([
		"attention",
		"provider-conversation-metadata",
	]);
	expect(report).toHaveBeenCalledWith(
		"[main-window services] cleanup failed",
		attentionFailure,
	);
	expect(report).toHaveBeenCalledWith(
		"[main-window services] cleanup failed",
		metadataFailure,
	);
});

test("a retired generation cannot run its cleanup again after a replacement starts", () => {
	const fixture = lifecycleFixture();
	const stopPrevious = startMainWindowGlobalServices(fixture.services);
	stopPrevious();
	expect(fixture.publish()).toEqual([]);
	const stopCurrent = startMainWindowGlobalServices(fixture.services);
	stopPrevious();
	expect(fixture.publish()).toEqual(serviceNames);
	expect(fixture.stopped).toHaveLength(serviceNames.length);
	stopCurrent();
	expect(fixture.publish()).toEqual([]);
	expect(fixture.stopped).toHaveLength(serviceNames.length * 2);
});

test("starts and retires main-window services as one lifecycle unit", () => {
	const calls: string[] = [];
	const start = (name: string) =>
		vi.fn(() => {
			calls.push(`start:${name}`);
			return () => calls.push(`stop:${name}`);
		});
	const reconcileProjects = vi.fn(async () => {
		calls.push("start:project-reconciliation");
	});
	const reconcileCanonicalStops = vi.fn(async () => {
		calls.push("start:canonical-stop-reconciliation");
	});
	const requestRuntimeProjection = vi.fn();
	const installRuntimeProjectionReconciler = vi.fn(() => {
		calls.push("start:runtime-projection");
		return {
			request: requestRuntimeProjection,
			stop: () => calls.push("stop:runtime-projection"),
		};
	});
	const installManagedAgentSemanticObserver = vi.fn(() => {
		calls.push("start:managed-agent-semantic");
		return () => calls.push("stop:managed-agent-semantic");
	});
	const installRuntimeChangeWatch = vi.fn(() => {
		calls.push("start:runtime-changes");
		return () => calls.push("stop:runtime-changes");
	});

	const stop = startMainWindowGlobalServices({
		installAttentionNotifier: start("attention"),
		installAppIconBadge: start("app-icon-badge"),
		installWorkTimeStats: start("work-time-stats"),
		installRuntimeProjectionReconciler,
		installManagedAgentSemanticObserver,
		installRuntimeChangeWatch,
		installProviderConversationMetadata: start("provider-conversation-metadata"),
		installManagerLinkSync: start("manager-link-sync"),
		installNotificationActivation: start("notification-activation"),
		installDiscoveryStateGc: start("discovery-state-gc"),
		installLowDiskWorktrees: start("low-disk-worktrees"),
		reconcileCanonicalStops,
		reconcileProjects,
		startRegistry: start("registry"),
	});

	expect(calls).toEqual([
		"start:attention",
		"start:app-icon-badge",
		"start:work-time-stats",
		"start:runtime-projection",
		"start:managed-agent-semantic",
		"start:runtime-changes",
		"start:provider-conversation-metadata",
		"start:manager-link-sync",
		"start:notification-activation",
		"start:discovery-state-gc",
		"start:low-disk-worktrees",
		"start:project-reconciliation",
		"start:registry",
		"start:canonical-stop-reconciliation",
	]);
	expect(reconcileProjects).toHaveBeenCalledOnce();
	expect(reconcileCanonicalStops).toHaveBeenCalledOnce();
	expect(installManagedAgentSemanticObserver).toHaveBeenCalledWith(
		requestRuntimeProjection,
	);
	expect(installRuntimeChangeWatch).toHaveBeenCalledWith(
		requestRuntimeProjection,
	);

	const started = calls.length;
	stop();
	expect(calls.slice(started)).toEqual([
		"stop:registry",
		"stop:low-disk-worktrees",
		"stop:discovery-state-gc",
		"stop:notification-activation",
		"stop:manager-link-sync",
		"stop:provider-conversation-metadata",
		"stop:runtime-changes",
		"stop:managed-agent-semantic",
		"stop:runtime-projection",
		"stop:work-time-stats",
		"stop:app-icon-badge",
		"stop:attention",
	]);
});
