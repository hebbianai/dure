import {
	type InputReceipt,
	type ResizeReceipt,
	type TerminalEvent,
	ViewportAnchorStatus,
	type ViewportFrame,
	type WheelReceipt,
} from "@/contracts/terminalStateProtocol";
import type { DecodedTerminalStateRecord } from "../protocol/terminalStateProtocol";
import type { TerminalInputFence } from "./terminalInputIntent";
import {
	createTerminalViewportFrameReplica,
	reduceTerminalViewportFrame,
	type TerminalViewportFrameReduction,
	type TerminalViewportFrameReplica,
} from "./terminalViewportFrameReplica";

export interface InstalledTerminalViewportFrame {
	readonly schemaMinor: number;
	readonly frame: ViewportFrame;
}

export type StructuredTerminalViewportRecordReduction =
	| TerminalViewportFrameReduction<InstalledTerminalViewportFrame>
	| {
			readonly status: "receipt";
			readonly terminalEpoch: string;
			readonly receipt:
				| { readonly kind: "input"; readonly value: InputReceipt }
				| { readonly kind: "resize"; readonly value: ResizeReceipt }
				| { readonly kind: "wheel"; readonly value: WheelReceipt };
	  }
	| {
			readonly status: "event";
			readonly terminalEpoch: string;
			readonly event: TerminalEvent;
	  }
	| { readonly status: "invalid"; readonly reason: string };

export function primeStructuredTerminalViewport(
	attachmentId: string,
	receipt: {
		readonly terminalEpoch: string;
		readonly throughOutputSeq: string;
		readonly stateRevision: string;
	},
): TerminalViewportFrameReplica<InstalledTerminalViewportFrame> {
	return createTerminalViewportFrameReplica(attachmentId, {
		terminalEpoch: receipt.terminalEpoch,
		throughOutputSeq: BigInt(receipt.throughOutputSeq),
		stateRevision: BigInt(receipt.stateRevision),
	});
}

export function reduceStructuredTerminalViewportRecord(
	replica: TerminalViewportFrameReplica<InstalledTerminalViewportFrame>,
	attachmentId: string,
	decoded: DecodedTerminalStateRecord,
): StructuredTerminalViewportRecordReduction {
	if (decoded.record.body.case === "event") {
		return {
			status: "event",
			terminalEpoch: decoded.record.terminalEpoch,
			event: decoded.record.body.value,
		};
	}
	if (decoded.record.body.case === "inputReceipt") {
		return {
			status: "receipt",
			terminalEpoch: decoded.record.terminalEpoch,
			receipt: { kind: "input", value: decoded.record.body.value },
		};
	}
	if (decoded.record.body.case === "resizeReceipt") {
		return {
			status: "receipt",
			terminalEpoch: decoded.record.terminalEpoch,
			receipt: { kind: "resize", value: decoded.record.body.value },
		};
	}
	if (decoded.record.body.case === "wheelReceipt") {
		return {
			status: "receipt",
			terminalEpoch: decoded.record.terminalEpoch,
			receipt: { kind: "wheel", value: decoded.record.body.value },
		};
	}
	if (decoded.record.body.case !== "viewportFrame") {
		return {
			status: "invalid",
			reason: "structured terminal expected a complete viewport frame",
		};
	}
	const frame = decoded.record.body.value;
	return reduceTerminalViewportFrame(replica, {
		attachmentId,
		terminalEpoch: decoded.record.terminalEpoch,
		stateRevision: decoded.record.stateRevision,
		throughOutputSeq: decoded.record.throughOutputSeq,
		projectionRevision: frame.projectionRevision,
		damageBaseProjectionRevision: frame.damageBaseProjectionRevision,
		appliedIntentSeq: frame.appliedIntentSeq,
		frame: { schemaMinor: decoded.record.schemaMinor, frame },
	});
}

/** A negotiated return to the tail without a scroll intent can be the
 * Host's exit picture. Buffer switches and pruned or clamped anchors are
 * ordinary changes to the live viewport. */
export function isExitTailCandidate(
	previous: TerminalViewportFrameReplica<InstalledTerminalViewportFrame>,
	next: TerminalViewportFrameReplica<InstalledTerminalViewportFrame>,
	capabilities: ReadonlySet<string>,
): boolean {
	const pinned = previous.frame?.frame;
	const tail = next.frame?.frame;
	return pinned?.followTail === false && tail?.followTail === true &&
		pinned.activeBuffer === tail.activeBuffer &&
		tail.anchorStatus === ViewportAnchorStatus.FOLLOW_TAIL &&
		next.appliedIntentSeq === previous.appliedIntentSeq &&
		capabilities.has("terminal_exit_tail_v1");
}

/** The last screen of a session that ended. Nothing reads what is typed there
 * any more, so it shows no cursor. */
export function endedTerminalViewport(
	replica: TerminalViewportFrameReplica<InstalledTerminalViewportFrame>,
): TerminalViewportFrameReplica<InstalledTerminalViewportFrame> {
	const { frame: installed } = replica;
	if (!installed?.frame.cursor) return replica;
	return {
		...replica,
		frame: { ...installed, frame: { ...installed.frame, cursor: undefined } },
	};
}

export function terminalViewportInputFence(
	replica: TerminalViewportFrameReplica<InstalledTerminalViewportFrame>,
): TerminalInputFence | null {
	if (replica.terminalEpoch === null || replica.frame === null) return null;
	return {
		schemaMinor: replica.frame.schemaMinor,
		terminalEpoch: replica.terminalEpoch,
		throughOutputSeq: replica.throughOutputSeq,
		stateRevision: replica.stateRevision,
	};
}
