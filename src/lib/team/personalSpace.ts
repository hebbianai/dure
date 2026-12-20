// Whether this computer's personal workspace (#2651) is on, for the whole
// window, kept current as team chat's switch is (`teamSpace.ts`): read again
// whenever a window turned it. Its switch is the person's, off until they
// turn it on, and needs no team chat.
import {
	onPersonalTurned,
	type PersonalSpaceStatus,
	personalSpace as readPersonalSpace,
	turnPersonal,
} from "@/lib/ipc/personalWorkspace";
import { createSwitchSource, type StatusSwitch } from "@/lib/team/teamSpaceSource";

const PERSONAL_SWITCH: StatusSwitch<PersonalSpaceStatus> = {
	on: (status) => status.on,
	// Off holds nothing open; on, which workspace it is comes with the next
	// reading.
	turned: (status, on) => (on ? { ...status, on } : { offered: status.offered, on: false }),
	unsavedOff: "hosting.personal_switch_off",
};

export const personalSpace = createSwitchSource(
	{ read: readPersonalSpace, turn: turnPersonal, onChange: onPersonalTurned },
	PERSONAL_SWITCH,
);
