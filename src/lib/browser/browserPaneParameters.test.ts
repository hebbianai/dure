import { expect, it } from "vitest";
import { trackBrowserPaneParameters } from "./browserPaneParameters";

const none = { binding: undefined, creation: undefined };
const pending = { binding: undefined, creation: { operationId: "one" } };
const bound = { binding: { resource: "one" }, creation: undefined };

it("knows its own saves when they come back, however late and together", () => {
	const parameters = trackBrowserPaneParameters(none);
	parameters.save(pending);
	parameters.save(none);
	parameters.save(bound);

	expect(parameters.receive(none)).toBe(false);
	expect(parameters.receive(pending)).toBe(false);
	expect(parameters.receive({ ...bound })).toBe(false);
});

it("takes anything it did not save as a request, also after its own saves", () => {
	const parameters = trackBrowserPaneParameters(none);
	expect(parameters.receive(bound)).toBe(true);
	expect(parameters.receive(bound)).toBe(false);

	parameters.save(pending);
	expect(parameters.receive(pending)).toBe(false);
	// Shown again from outside: the earlier save does not stand for it.
	expect(parameters.receive(bound)).toBe(true);
	expect(parameters.receive(pending)).toBe(true);
});

it("forgets saves that an outside request overtook", () => {
	const parameters = trackBrowserPaneParameters(none);
	parameters.save(pending);
	expect(parameters.receive(bound)).toBe(true);
	expect(parameters.receive(pending)).toBe(true);
});
