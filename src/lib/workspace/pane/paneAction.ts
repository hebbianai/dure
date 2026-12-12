type PaneActionValue = string | number | boolean | null;
export type PaneActionArguments = Readonly<Record<string, PaneActionValue>>;

export interface PaneActionRefusal {
	readonly code: string;
	readonly message: string;
	readonly retryable: boolean;
	readonly nextAction?: string;
	/** Set only by the dispatcher before invoking any pane action handler. */
	readonly execution?: "not_started";
}

export function unmountedPaneActionRefusal(paneId: string): PaneActionRefusal {
	return {
		code: "pane_not_found",
		message: `pane ${paneId} is not mounted; no action handler ran`,
		retryable: false,
		execution: "not_started",
		nextAction: `Open the existing pane and confirm it with \`dure client pane state ${paneId}\`. Then retry the action with a new idempotency key. The previous key retains this not-started refusal; do not use a new key for pending or uncertain operations.`,
	};
}

/** A mounted pane that has no handler for this action now. */
export function unavailablePaneActionRefusal(
	paneId: string,
	action: string,
	pane: { readonly available: readonly string[]; readonly detached: boolean },
): PaneActionRefusal {
	const offered = pane.available.length
		? `available actions: ${pane.available.join(", ")}`
		: "the pane currently offers no actions";
	return {
		code: "pane_action_unavailable",
		message: `pane ${paneId} does not offer action ${action}`,
		retryable: false,
		execution: "not_started",
		nextAction: pane.detached
			? `${offered}. The pane is detached: if the action needs its terminal, make the pane larger, show it or close its large window, then retry with a new idempotency key.`
			: offered,
	};
}

interface PaneActionParameter {
	readonly type: "string" | "number" | "integer" | "boolean";
	readonly minimum?: number;
	readonly required?: boolean;
	readonly nullable?: boolean;
	readonly values?: readonly PaneActionValue[];
	readonly description?: string;
}

export interface PaneActionDefinition {
	readonly description: string;
	readonly error?: string;
	readonly parameters: Readonly<Record<string, PaneActionParameter>>;
	readonly unavailable?: PaneActionRefusal;
	readonly current?: PaneActionArguments;
}

/** A public, JSON-serializable observation from the action's owning domain.
 * Never put credentials, route capabilities or private runtime receipts here. */
export type PaneActionExecution =
	| {
			readonly outcome: "applied" | "unchanged" | "pending";
			readonly value?: unknown;
	  }
	| {
			readonly outcome: "refused" | "failed";
			readonly error: PaneActionRefusal;
	  };

export type PaneActionHandler = ((input?: unknown) => Promise<unknown>) & {
	readonly definition?: PaneActionDefinition;
};

export type DeclaredPaneAction = ((
	input?: unknown,
) => Promise<PaneActionExecution>) & {
	readonly definition: PaneActionDefinition;
};

function invalidArguments(message: string): PaneActionExecution {
	return {
		outcome: "refused",
		error: { code: "pane_action_arguments_invalid", message, retryable: false },
	};
}

/** The callable action is also its description. UI and external callers cross
 * the same argument/availability boundary before the domain handler runs. */
export function definePaneAction(
	definition: PaneActionDefinition,
	run: (input: PaneActionArguments) => Promise<PaneActionExecution>,
): DeclaredPaneAction {
	const parameterNames = Object.keys(definition.parameters);
	return Object.assign(
		async (input: unknown = {}): Promise<PaneActionExecution> => {
			if (definition.unavailable)
				return { outcome: "refused", error: definition.unavailable };
			if (!input || typeof input !== "object" || Array.isArray(input)) {
				return invalidArguments("Action arguments must be an object.");
			}
			const values = input as Record<string, unknown>;
			if (Object.keys(values).some((key) => !parameterNames.includes(key))) {
				return invalidArguments(
					"Action arguments contain an unknown parameter.",
				);
			}
			for (const [key, parameter] of Object.entries(definition.parameters)) {
				const value = values[key];
				if (value === undefined && !parameter.required) continue;
				if (
					(value === null
						? !parameter.nullable
						: parameter.type === "integer"
							? !Number.isSafeInteger(value)
							: typeof value !== parameter.type) ||
					(typeof value === "string" && value.length > 4096) ||
					(typeof value === "number" && !Number.isFinite(value)) ||
					(typeof value === "number" &&
						parameter.minimum !== undefined &&
						value < parameter.minimum) ||
					(parameter.values &&
						!parameter.values.includes(value as PaneActionValue))
				)
					return invalidArguments(`Invalid value for ${key}.`);
			}
			return run(values as PaneActionArguments);
		},
		{ definition },
	);
}
