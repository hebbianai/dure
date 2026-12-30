// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { EnvironmentsPage } from "./EnvironmentsPage";

const mocks = vi.hoisted(() => ({
	transition: vi.fn(),
	refresh: vi.fn(async () => {}),
	resumeAvailable: true,
}));
vi.mock("@/lib/ipc/dureWorkspaceEnvironment", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/ipc/dureWorkspaceEnvironment")
	>()),
	transitionEnvironment: mocks.transition,
}));
vi.mock("@/lib/environments/useWorkspaceEnvironments", () => ({
	useWorkspaceEnvironments: () => ({
		refresh: mocks.refresh,
		snapshot: {
			authority: "local",
			resumeAvailable: mocks.resumeAvailable,
			environments: ["suspended", "running"].map((status) => ({
				id: status,
				name: status,
				status,
				canSuspend: true,
				connection: {},
			})),
		},
	}),
}));

afterEach(cleanup);
it("shows one cost note beside a resumable VM and resumes in one click", async () => {
	mocks.resumeAvailable = true;
	render(<EnvironmentsPage onClose={vi.fn()} />);
	expect(screen.getAllByText(t("environments.resumeCost"))).toHaveLength(1);
	fireEvent.click(
		screen.getByRole("button", { name: t("environments.resume") }),
	);
	expect(mocks.transition).toHaveBeenCalledExactlyOnceWith(
		expect.objectContaining({ id: "suspended" }),
		"resume",
		"local",
	);
	await waitFor(() => expect(mocks.refresh).toHaveBeenCalledOnce());
});

it("honors the backend capability without hiding suspend or destroy", () => {
	mocks.resumeAvailable = false;
	render(<EnvironmentsPage onClose={vi.fn()} />);
	expect(screen.queryByText(t("environments.resumeCost"))).toBeNull();
	expect(
		screen.queryByRole("button", { name: t("environments.resume") }),
	).toBeNull();
	expect(
		screen.getByRole("button", { name: t("environments.suspend") }),
	).toBeTruthy();
	expect(
		screen.getAllByRole("button", { name: t("environments.destroy") }),
	).toHaveLength(2);
});
