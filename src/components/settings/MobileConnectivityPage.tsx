/**
 * Settings → Phone. Figma `dure-UI` 3326:87446, 87594 and 87746.
 *
 * The pairing offer starts the hub and waits for relay registration, so
 * the person does not have to configure either to connect their phone.
 * Installation is for the first phone. Whenever SSH servers are configured,
 * choosing direct access is a separate step before drawing the code.
 *
 * # The backend hosts the hub
 *
 * The device list comes from the hub the Dure backend hosts; the app hosts
 * none (#1246). A failed read shows the failure instead of the wizard. When
 * phones cannot connect at all, one notice takes the place of the wizard and device list
 * (`PhoneConnectionNotice`). While nothing serves them yet, the page offers
 * nothing and says it is getting the connection ready. `mobilePageBody`
 * decides which.
 */

import { ArrowRight, TriangleAlert } from "lucide-react";
import { useCallback, useEffect, useEffectEvent, useRef, useState } from "react";
import { useCopyFeedback } from "@/components/common/useCopyFeedback";
import { PageTitle } from "@/components/settings/PageTitle";
import { DeviceList } from "@/components/settings/PairedDeviceList";
import {
	MobileNotice,
	PhoneConnectionNotice,
} from "@/components/settings/PhoneConnectionNotice";
import { PairingCodePanel, QrPanel } from "@/components/settings/PairingCodePanel";
import {
	PairingServers,
	ScanStep,
	SentenceWithLink,
	Step,
	StepActions,
	StepHeading,
} from "@/components/settings/PairingSteps";
import { ServerPairStep } from "@/components/settings/ServerPairStep";
import { ServerPhones } from "@/components/settings/ServerPhones";
import { StillBeingRemoved } from "@/components/settings/StillBeingRemoved";
import { usePairingCodeState } from "@/components/settings/usePairingCodeState";
import { useRemovals } from "@/components/settings/useRemovals";
import { knownToHaveNoSshServers, useServerPhones } from "@/components/settings/useServerPhones";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { Segmented } from "@/components/ui/segmented";
import { useHubHostState } from "@/lib/hub/useHubHostState";
import { t } from "@/lib/i18n";
import {
	type AskedServer,
	type PairedDevice,
	type QrMatrix,
	homeDir,
	hubCodeWithdraw,
	hubConnectionOn,
	hubDeviceRevoke,
	hubDevices,
	hubPairingOffer,
	hubPushService,
	hubRemovalRetry,
	hubRemovalStop,
	mobilePairingNetworks,
	mobilePairingQr,
	mobilePairingSupportsHostIds,
} from "@/lib/ipc";
import {
	type MobilePlatform,
	type MobileStage,
	MOBILE_INSTALL_URL,
	ONE_TIME_CODES_SINCE,
	type PairingCode,
	mobilePageBody,
	momentAfter,
	momentNow,
	pairingNeedsUpdate,
	preferredPairingAddress,
	type PushServiceLine,
	pushServiceLine,
} from "@/lib/settings/mobilePairing";
import {
	type PhoneServer,
	SERVER_PHONES_SINCE,
	serversToAsk,
} from "@/lib/settings/serverPhones";
import { cn } from "@/lib/utils";
import { WholeWords } from "@/components/ui/whole-words";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";

/** The code on screen. Keep its identity until the hub confirms withdrawal. */
interface Offer extends PairingCode {
	matrix: QrMatrix;
	payload: string;
	/** How long a one-time code was good for when it was drawn. */
	lifetimeMinutes?: number;
}

export function MobileConnectivityPage({
	onShowBackend,
	onShowUpdates,
}: {
	/** Open one server's row in Settings → Servers. */
	onShowBackend?: (profileId: string) => void;
	onShowUpdates?: () => void;
} = {}) {
	const host = useHubHostState();
	const [devices, setDevices] = useState<PairedDevice[]>([]);
	/** 목록을 한 번은 읽었는지. 읽기 전에 마법사를 그리면 등록된 폰이 있는
	 *  사람에게 화면이 한 번 깜빡인 뒤 목록으로 바뀐다. */
	const [loaded, setLoaded] = useState(false);
	/** 사람이 직접 연 단계. 없으면 기기 유무가 정한다. */
	const [stage, setStage] = useState<MobileStage | undefined>();
	const [error, setError] = useState<string | undefined>();
	/** Why the last device read failed. */
	const [readError, setReadError] = useState<string | undefined>();
	const [offer, setOffer] = useState<Offer | undefined>();
	const [needsUpdate, setNeedsUpdate] = useState(false);
	const checked = useRef(false);
	const [offerError, setOfferError] = useState<string | undefined>();
	/** The phone app is from before one-time codes. `mintOffer` reads the ref,
	 *  for the reason `offerRef` gives. */
	const [olderApp, setOlderApp] = useState(false);
	const olderAppRef = useRef(false);
	/** The server a phone is being paired with, in place of this computer. */
	const [pairingServer, setPairingServer] = useState<PhoneServer | undefined>();
	const [excluded, setExcluded] = useState<ReadonlySet<string>>(new Set());
	// The choice is fixed when the person continues, including for replacement codes.
	const [sshHostIds, setSshHostIds] = useState<string[]>([]);
	const servers = useServerPhones(SERVER_PHONES_SINCE !== undefined);
	/** The servers to ask when a phone of this computer is removed. A ref, for
	 *  the reason `offerRef` gives. */
	const serversOf = useRef<(deviceId: string) => AskedServer[]>(() => []);
	serversOf.current = (deviceId) => {
		const phone = devices.find(({ device_id }) => device_id === deviceId);
		return serversToAsk(phone ?? { device_id: deviceId, label: "" }, servers.rows);
	};
	/** The servers whose own lists are read again once a removal asked them, by
	 *  the device that was removed. */
	const askedOf = useRef(new Map<string, readonly AskedServer[]>());
	/** The phone that is being removed here: no other row is pressed meanwhile. */
	const [revoking, setRevoking] = useState<string | undefined>();
	const alive = useRef(true);
	/**
	 * 제안의 사본과 "만드는 중" 표시.
	 *
	 * `mintOffer`가 상태를 **의존성으로** 읽으면 제안이 바뀔 때마다 새 함수가
	 * 되고, 그것을 실행하는 2단계의 effect가 다시 돈다 — 코드 재생성 한 번이
	 * 기기 두 개를 등록했다. 신원이 고정된 함수가 ref로 현재 값을 본다.
	 */
	const offerRef = useRef<Offer | undefined>(undefined);
	const minting = useRef(false);
	const [drawing, setDrawing] = useState<"withdrawing" | "drawing">();
	/** Whether a code that finishes drawing can still be shown. */
	const pairing = useRef(false);
	/** The code of a step that was left, while it is taken back. */
	const leaving = useRef<Promise<boolean> | undefined>(undefined);

	const load = useCallback(async () => {
		try {
			const paired = await hubDevices();
			if (!alive.current) return paired;
			setDevices(paired);
			setReadError(undefined);
			setLoaded(true);
			return paired;
		} catch (cause) {
			if (alive.current) {
				setReadError(String(cause));
				setLoaded(true);
			}
			return undefined;
		}
	}, []);

	useEffect(() => {
		alive.current = true;
		return () => {
			alive.current = false;
		};
	}, []);

	const reload = useCallback(() => void load(), [load]);
	// The list is read again once the backend's hub serves, after a move or
	// a wait, or once what kept phones out is gone.
	const connectable = host.notice === null;
	useEffect(() => {
		void load();
	}, [load, host.route, connectable]);

	const { removals, read: readRemovals } = useRemovals(reload);

	/** Remove a device here. Its servers follow by themselves, and the page
	 *  lists what is left (`StillBeingRemoved`). */
	const removeHere = useCallback(
		async (deviceId: string, label?: string) => {
			const asked = serversOf.current(deviceId);
			await hubDeviceRevoke(deviceId, label, asked);
			askedOf.current.set(deviceId, asked);
			await readRemovals();
		},
		[readRemovals],
	);

	// Each server's own row follows once it was asked.
	const { read: readServer } = servers;
	useEffect(() => {
		for (const [deviceId, asked] of askedOf.current) {
			const removal = removals.find((one) => one.deviceId === deviceId);
			if (removal && removal.left.length === 0 && removal.unsure === null) continue;
			askedOf.current.delete(deviceId);
			for (const { profileId } of asked) void readServer(profileId);
		}
	}, [removals, readServer]);

	const finishPairing = useCallback(() => {
		offerRef.current = undefined;
		setOffer(undefined);
		setExcluded(new Set());
		setStage(undefined);
	}, []);

	// Back and New code can overlap. Keep one withdrawal in flight, and
	// keep its identity for a retry if the hub does not answer.
	const withdraw = useCallback((code: Offer, replace = false) => {
		if (leaving.current) return leaving.current;
		setOffer(undefined);
		leaving.current = (async () => {
			try {
				const outcome = await hubCodeWithdraw(code.deviceId, code.endsAt !== undefined);
				if (outcome === "redeemed" && code.endsAt !== undefined) {
					offerRef.current = { ...code, used: true };
					setOffer(offerRef.current);
					return true;
				}
				if (outcome === "redeemed" && alive.current) {
					// Older hubs report every registration as redeemed. Only an
					// explicit replacement removes one, after a successful read.
					const listed = await hubDevices();
					const phone = listed.find(({ device_id }) => device_id === code.deviceId);
					if (replace && phone && phone.connected === undefined) {
						await removeHere(code.deviceId);
					} else {
						setDevices(listed);
					}
					if (phone?.connected) {
						finishPairing();
						return true;
					}
				}
				offerRef.current = undefined;
				return false;
			} finally {
				leaving.current = undefined;
			}
		})();
		return leaving.current;
	}, [finishPairing, removeHere]);

	const mintOffer = useCallback(async (replace = false) => {
		if (minting.current || (offerRef.current?.used && !replace)) return;
		minting.current = true;
		setOfferError(undefined);
		try {
			const previous = offerRef.current;
			if (previous || leaving.current) {
				setDrawing("withdrawing");
				const pending = previous ? withdraw(previous, replace) : leaving.current;
				if (await pending) return;
			}
			if (!pairing.current) return;
			setDrawing("drawing");
			const oneTime = ONE_TIME_CODES_SINCE !== undefined && !olderAppRef.current;
			// Even an empty selection needs the phone's key for later access.
			const inviteSsh = !oneTime || !knownToHaveNoSshServers();
			// An older backend may still need an address for its invitation.
			const networks = await mobilePairingNetworks().catch((error) => {
				if (inviteSsh) throw error;
				return [];
			});
			if (!alive.current || !pairing.current) return;
			const asked = momentNow();
			const made = await hubPairingOffer(
				t("settings.hubRelay.defaultDeviceName"),
				preferredPairingAddress(networks),
				// 빈 문자열이면 백엔드가 기본 릴레이를 쓴다. 고를 것이 하나뿐이라
				// 화면에서 묻지 않는다.
				"",
				oneTime,
				sshHostIds,
				inviteSsh,
			);
			const answered = momentNow();
			const left = made.redeemable_for_ms;
			let matrix: QrMatrix;
			try {
				matrix = await mobilePairingQr(made.payload);
			} catch (cause) {
				await hubCodeWithdraw(made.device_id, left !== null);
				throw cause;
			}
			offerRef.current = {
				deviceId: made.device_id,
				matrix,
				payload: made.payload,
				...(left !== null && {
					endsAt: momentAfter(asked, left),
					takenUntil: momentAfter(answered, left),
					lifetimeMinutes: Math.round(left / 60_000),
				}),
			};
			if (!pairing.current) await withdraw(offerRef.current);
			else setOffer(offerRef.current);
		} catch (cause) {
			if (alive.current) {
				if (pairingNeedsUpdate(String(cause))) setNeedsUpdate(true);
				setOfferError(String(cause));
			}
		} finally {
			minting.current = false;
			setDrawing(undefined);
		}
	}, [withdraw, sshHostIds]);

	const openPairing = useCallback(() => {
		pairing.current = true;
		void mintOffer();
		return (usedId?: string) => {
			pairing.current = false;
			const code = offerRef.current;
			if (!code || code.used) return;
			if (code.deviceId === usedId) {
				if (alive.current) {
					finishPairing();
					void load();
				}
				return;
			}
			void withdraw(code).catch((cause) => setOfferError(String(cause)));
		};
	}, [finishPairing, load, mintOffer, withdraw]);

	/** Remove a phone. It gets in here no more as soon as this is done, whatever
	 *  its servers say. One that could not be removed stays on the list. */
	const revoke = ({ device_id: deviceId, label }: PairedDevice) => {
		if (revoking) return;
		setRevoking(deviceId);
		setError(undefined);
		void (async () => {
			let removed = false;
			try {
				await removeHere(deviceId, label);
				removed = true;
			} catch (cause) {
				if (alive.current) setError(String(cause));
			}
			await load();
			if (alive.current) setRevoking(undefined);
			// The phone that used the code on screen is gone, so is the code.
			if (removed && alive.current && offerRef.current?.deviceId === deviceId) {
				offerRef.current = undefined;
				setOffer(undefined);
				if (pairing.current) void mintOffer();
			}
		})();
	};

	const { sshHosts } = servers;
	const hasServers = sshHosts.length > 0;
	const steps = hasServers && devices.length === 0 ? 3 : 2;
	// One check per open page, including Back and additional phones. If it
	// fails or is still pending, the offer checks the person's actual choice.
	useEffect(() => {
		if (!hasServers || checked.current) return;
		checked.current = true;
		void mobilePairingSupportsHostIds().then(
			(supported) => {
				if (alive.current && supported === false) setNeedsUpdate(true);
			},
			() => {},
		);
	}, [hasServers]);
	const ids = needsUpdate ? [] : sshHosts.filter(({ id }) => !excluded.has(id)).map(({ id }) => id);
	// A pending replacement already captured the old IDs. Only the same
	// choice can return to its step before the hub has answered.
	const changed = ids.length !== sshHostIds.length || ids.some((id) => !sshHostIds.includes(id));
	const busy = drawing === "drawing" || (drawing === "withdrawing" && changed);
	const missing = sshHostIds.some((id) => !sshHosts.some((host) => host.id === id));
	const beginPairing = () => {
		setSshHostIds(ids);
		setStage("pair");
	};

	const start = hasServers ? () => setStage("servers") : beginPairing;

	const removalRows = removals.map((removal) => ({
		removal,
		retry: () => hubRemovalRetry(removal.deviceId),
		stop: () => hubRemovalStop(removal.deviceId),
	}));

	const body = mobilePageBody({
		host,
		stage: stage === "servers" && !hasServers ? undefined : stage,
		loaded,
		deviceCount: devices.length,
		readFailed: readError !== undefined,
	});

	if (detectDesktopPlatform() === "windows")
		return (
			<>
				<PageTitle title={t("settings.nav.phone")} />
				<p className="text-sm text-muted-foreground">
					<WholeWords text={t("settings.hubRelay.notOnWindows")} />
				</p>
			</>
		);

	if (pairingServer)
		return (
			<>
				<PageTitle title={t("settings.nav.phone")} />
				<ServerPairStep
					server={pairingServer}
					readDevices={servers.devices}
					onClose={() => {
						servers.expectChange(pairingServer.profileId);
						setPairingServer(undefined);
					}}
					onLeft={servers.read}
				/>
			</>
		);

	// The connection turns on as the code appears. Keep its note by the
	// actions so losing the line doesn't move the step counter.
	const connectionNote = body !== "notice" && loaded && !readError && devices.length === 0 && !offer && (
		<ConnectionOffNote route={host.route} />
	);
	return (
		<>
			<PageTitle
				title={t("settings.nav.phone")}
				desc={
					hasServers
						? t("settings.mobile.subtitleWithServers")
						: t("settings.mobile.subtitle")
				}
			>
				{body !== "notice" && <PushServiceNote route={host.route} />}
				{body !== "install" && body !== "servers" && connectionNote}
			</PageTitle>
			{host.notice && <PhoneConnectionNotice notice={host.notice} />}
			{body !== "notice" &&
				body !== "readFailed" &&
				body !== "loading" &&
				body !== "waiting" &&
				(error ?? readError) && (
				<MobileNotice
					sentence={t(error ? "settings.mobile.devices.removeFailed" : "settings.mobile.devices.readFailed")}
					details={error ?? readError}
				/>
			)}
			{body === "notice" || body === "loading" ? null : body === "waiting" ? (
				<p className="text-sm text-muted-foreground">{t("settings.mobile.connection.waiting")}</p>
			) : body === "readFailed" ? (
				<MobileNotice
					sentence={t("settings.mobile.devices.readFailed")}
					details={readError}
					action={{
						label: t("common.retry"),
						run: async () => {
							await load();
						},
					}}
				/>
			) : body === "devices" ? (
				<DeviceList
					devices={devices}
					hosts={sshHosts}
					onShowUpdates={onShowUpdates}
					adding={busy && !hasServers}
					onAdd={start}
					onRevoke={revoke}
					revoking={revoking}
				/>
			) : body === "install" ? (
				<>
					<InstallStep total={steps} />
					<StepActions
						onContinue={start}
						label={hasServers ? t("settings.mobile.pair.continue") : t("settings.mobile.install.pairCta")}
						busy={busy && !hasServers}
						note={connectionNote}
					/>
				</>
			) : body === "servers" ? (
				<>
					{needsUpdate ? (
						<>
							<StepHeading
								index={steps - 1}
								total={steps}
								title={t("settings.mobile.pair.computerOnly")}
								focusOnMount
							/>
							<RuntimeNotice onShowUpdates={onShowUpdates} />
						</>
					) : (
						<PairingServers total={steps} hosts={sshHosts} excluded={excluded} onChange={setExcluded} />
					)}
					<StepActions
						onContinue={beginPairing}
						label={t("settings.mobile.pair.continue")}
						note={connectionNote}
						busy={busy}
						onBack={() => {
							if (devices.length) setExcluded(new Set());
							setStage(undefined);
						}}
					/>
				</>
			) : (
				<PairStep
					total={steps}
					offer={offer}
					error={offerError}
					missing={missing}
					olderApp={olderApp}
					onOpen={openPairing}
					onNew={() => mintOffer(true)}
					onComputerOnly={sshHostIds.length ? () => setSshHostIds([]) : undefined}
					onShowUpdates={onShowUpdates}
					onRemove={revoke}
					onOlderApp={(older) => {
						if (minting.current) return;
						olderAppRef.current = older;
						setOlderApp(older);
						void mintOffer(true);
					}}
					onBack={() => setStage(hasServers ? "servers" : undefined)}
					onDone={async () => {
						if (!(await load())) return;
						// The user finishes after confirming the connection on the phone.
						finishPairing();
					}}
				/>
			)}
			{body !== "servers" && <StillBeingRemoved rows={removalRows} />}
			{/* Whatever this computer's own list says: a phone on a server doesn't
			    depend on it, also while nothing serves this computer's phones. */}
			{SERVER_PHONES_SINCE !== undefined &&
				body !== "pair" &&
				body !== "servers" &&
				body !== "loading" && (
				<ServerPhones
					servers={servers}
					// A code names this computer's own hub, which has to serve first:
					// the notice above says how, or it is not ready yet.
					onPair={
						body === "notice" || body === "waiting" ? undefined : setPairingServer
					}
					onShowBackend={onShowBackend}
				/>
			)}
		</>
	);
}

/**
 * Where phone alerts go, under the page's description, said only when it
 * isn't the official push service (`pushServiceLine`): a custom service as a
 * quiet note, a file that can't be used as the one fault. The person writes
 * that file and the app only reads it, so there is nothing to edit here. Read
 * again once the backend's hub serves.
 */
function PushServiceNote({ route }: { route: string }) {
	const [line, setLine] = useState<PushServiceLine | undefined>();
	useEffect(() => {
		let alive = true;
		// The home only shortens a file's path; without it the path is whole.
		Promise.all([hubPushService(), homeDir().catch(() => null)]).then(
			([inUse, home]) => {
				if (alive) setLine(pushServiceLine(inUse, home));
			},
			// A note only: without an answer the page stays as it is.
			() => {
				if (alive) setLine(undefined);
			},
		);
		return () => {
			alive = false;
		};
	}, [route]);
	if (!line) return null;
	const sentence = t(line.id, line.values);
	return line.fault ? (
		<p className="flex items-baseline gap-1.5 text-sm text-status-warn">
			<TriangleAlert aria-hidden="true" className="size-3 shrink-0 translate-y-0.5" />
			{sentence}
		</p>
	) : (
		<p className="text-sm text-muted-foreground">{sentence}</p>
	);
}

/** How often the line below reads the connection, while no phone is paired and
 *  this page is open. */
const CONNECTION_READ_MS = 5_000;

/**
 * One quiet line while the phone connection is off. Read from the connection
 * itself, not from the empty list: it outlives the last phone by a moment, and
 * a pairing turns it on before there is a phone.
 */
function ConnectionOffNote({ route }: { route: string }) {
	const [off, setOff] = useState(false);
	useEffect(() => {
		let alive = true;
		const read = () =>
			hubConnectionOn().then(
				(on) => {
					if (alive) setOff(!on);
				},
				// A note only: without an answer the page says nothing of it.
				() => {
					if (alive) setOff(false);
				},
			);
		void read();
		const reading = setInterval(() => void read(), CONNECTION_READ_MS);
		return () => {
			alive = false;
			clearInterval(reading);
		};
	}, [route]);
	if (!off) return null;
	return <p className="w-full text-sm text-muted-foreground">{t("settings.mobile.connectionOff")}</p>;
}

/** The install QR links to the selected platform's store. */
function InstallStep({ total }: { total: number }) {
	const [platform, setPlatform] = useState<MobilePlatform>("ios");
	const [matrix, setMatrix] = useState<QrMatrix | undefined>();
	const { status: copyStatus, copy } = useCopyFeedback({
		resetMs: 2000,
		write: (text) => navigator.clipboard.writeText(text),
	});
	const url = MOBILE_INSTALL_URL[platform];

	useEffect(() => {
		let alive = true;
		setMatrix(undefined);
		void (async () => {
			try {
				const grid = await mobilePairingQr(url);
				if (alive) setMatrix(grid);
			} catch {
				// QR을 못 그려도 링크 복사는 남는다. 이 자리에 오류 문장을 세우면
				// 실제로 할 수 있는 일(복사)이 경고 아래로 밀린다.
			}
		})();
		return () => {
			alive = false;
		};
	}, [url]);

	return (
		<>
			<StepHeading
				index={1}
				total={total}
				title={t("settings.mobile.install.heading")}
			/>
			<div className="flex flex-wrap items-start gap-10">
				<ol className="flex min-w-[min(100%,14rem)] flex-1 list-none flex-col gap-6">
					<Step index={1}>
						<p>{t("settings.mobile.install.step1")}</p>
						<div className="flex flex-col gap-2">
							<Segmented<MobilePlatform>
								variant="pills"
								// 시안의 트랙은 136px — 두 라벨만큼이다. 폭을 내용에 맞추지
								// 않으면 flex 열의 stretch가 트랙을 단계 폭까지 늘린다.
								className="w-fit"
								value={platform}
								onChange={setPlatform}
								options={[
									{ value: "ios", label: "iOS" },
									{ value: "android", label: "Android" },
								]}
							/>
							<SentenceWithLink
								sentence={t("settings.mobile.install.orSend")}
								link={
									copyStatus === "copied"
										? t("settings.mobilePairing.copied")
										: t("settings.mobile.install.copyLink")
								}
								onClick={() => void copy(url)}
							/>
						</div>
					</Step>
					<Step index={2}>
						<p>{t("settings.mobile.install.step2")}</p>
					</Step>
				</ol>
				<QrPanel matrix={matrix} label={t("settings.mobile.install.qrAlt")} />
			</div>
		</>
	);
}

function RuntimeNotice({
	onShowUpdates,
	onComputerOnly,
	details,
}: {
	onShowUpdates?: () => void;
	onComputerOnly?: () => void;
	details?: string;
}) {
	return (
		<MobileNotice
			sentence={t("settings.mobile.pair.updateRuntime")}
			details={details}
			action={onShowUpdates && { label: t("settings.nav.storage"), run: async () => onShowUpdates() }}
		>
			{onComputerOnly && (
				<Button size="sm" onClick={onComputerOnly}>{t("settings.mobile.pair.computerOnly")}</Button>
			)}
		</MobileNotice>
	);
}

/** The page owns the offer. This last step displays it. */
function PairStep({
	total,
	offer,
	error,
	missing,
	olderApp,
	onOpen,
	onNew,
	onComputerOnly,
	onShowUpdates,
	onOlderApp,
	onRemove,
	onBack,
	onDone,
}: {
	total: number;
	offer: Offer | undefined;
	error: string | undefined;
	missing: boolean;
	/** The person asked for the code of an older phone app. */
	olderApp: boolean;
	/** The step is on screen, until the function it returns runs. */
	onOpen: () => (usedId?: string) => void;
	/** Draw another code. */
	onNew: () => Promise<void>;
	onComputerOnly?: () => void;
	onShowUpdates?: () => void;
	onOlderApp: (older: boolean) => void;
	/** Remove the phone that used the code; a new code follows. */
	onRemove: (device: PairedDevice) => void;
	onBack: () => void;
	onDone: () => void;
}) {
	const state = usePairingCodeState(offer);
	// A phone the list already identified may still be installing its keys,
	// even if the hub can no longer answer when the step closes.
	const taken = state.kind === "used" || state.kind === "paired";
	const usedId = useEffectEvent(() => taken ? state.device.device_id : undefined);
	useEffect(() => {
		if (missing) return;
		const close = onOpen();
		return () => close(usedId());
	}, [onOpen, missing]);

	// A backend may draw the other kind than the one asked for.
	const oneTime = offer
		? offer.endsAt !== undefined
		: ONE_TIME_CODES_SINCE !== undefined && !olderApp;
	// Older hubs do not report connections for legacy codes. The person
	// can still confirm on the phone and finish here.
	const canFinish = oneTime ? taken : offer !== undefined;
	const waitingForPhone = oneTime && offer !== undefined && state.kind === "open";
	const back = (
		<Button variant="ghost" size="lg" onClick={onBack}>
			<ArrowRight data-icon="inline-start" className="rotate-180" />
			{t("common.back")}
		</Button>
	);
	if (missing || error) {
		const changed = missing || error?.includes("unknown SSH host ID");
		return (
			<>
				<StepHeading index={total} total={total} title={t("settings.mobile.pair.heading")} />
				{!changed && error && pairingNeedsUpdate(error) ? (
					<RuntimeNotice details={error} onShowUpdates={onShowUpdates} onComputerOnly={onComputerOnly} />
				) : (
					<MobileNotice
						sentence={changed ? t("settings.mobile.pair.serversChanged") : t("settings.mobile.pair.failed")}
						details={error}
						action={changed ? undefined : { label: t("settings.mobile.pair.regenerate"), run: onNew }}
					/>
				)}
				<div className="mt-auto flex pt-8">{back}</div>
			</>
		);
	}

	return (
		<>
			<StepHeading
				index={total}
				total={total}
				title={t("settings.mobile.pair.heading")}
				description={t("settings.mobile.pair.desc")}
			/>
			<div className="flex flex-wrap items-start gap-10">
				{/* Once a phone has used the code the steps are behind the person, and
				    asking for another kind of code would remove that phone. */}
				<ol
					className={cn(
						"flex min-w-[min(100%,14rem)] flex-1 list-none flex-col gap-6",
						taken && "opacity-50",
					)}
				>
					<Step index={1}>
						<p>{t("settings.mobile.pair.step1")}</p>
						{taken ? null : oneTime ? (
							<SentenceWithLink
								sentence={t("settings.mobile.pair.needsVersion", {
									version: ONE_TIME_CODES_SINCE ?? "",
								})}
								link={t("settings.mobile.pair.olderApp")}
								onClick={() => onOlderApp(true)}
							/>
						) : (
							olderApp && (
								<SentenceWithLink
									sentence={t("settings.mobile.pair.forOlderApp")}
									link={t("settings.mobile.pair.useOneTime")}
									onClick={() => onOlderApp(false)}
								/>
							)
						)}
					</Step>
					<ScanStep />
					<Step index={3}>
						<p>
							{oneTime
								? t("settings.mobile.pair.step3OneTime")
								: t("settings.mobile.pair.step3")}
						</p>
						{offer?.lifetimeMinutes !== undefined && state.kind === "open" && (
							<p className="text-xs text-muted-foreground">
								{t("settings.mobile.pair.oneTime", { minutes: offer.lifetimeMinutes })}
							</p>
						)}
					</Step>
				</ol>
				<PairingCodePanel
					code={offer}
					state={state}
					onNew={onNew}
					onRemove={() => {
						if (state.kind === "used" || state.kind === "paired") onRemove(state.device);
					}}
				/>
			</div>
			<div className="mt-auto flex items-center justify-between gap-4 pt-8">
				{/* A phone has used the code, so there is nothing to go back to. */}
				{taken ? <span /> : back}
				{canFinish ? (
					<Button size="lg" onClick={onDone}>
						{t("common.done")}
					</Button>
				) : waitingForPhone ? (
					<p
						role="status"
						aria-live="polite"
						className="flex items-center gap-2 text-sm text-muted-foreground"
					>
						<DureLoader decorative />
						<span>{t("settings.mobile.pair.waitingForPhone")}</span>
					</p>
				) : null}
			</div>
		</>
	);
}
