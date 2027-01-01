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
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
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
import { type OneTimeCodes, useOneTimeCode } from "@/components/settings/useOneTimeCode";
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
import { startCurrentBackend } from "@/lib/ipc/durePreviousBackend";
import {
	type MobilePlatform,
	type MobileStage,
	MOBILE_INSTALL_URL,
	mobilePageBody,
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
	const [needsUpdate, setNeedsUpdate] = useState(false);
	const checked = useRef(false);
	/** The server a phone is being paired with, in place of this computer. */
	const [pairingServer, setPairingServer] = useState<PhoneServer | undefined>();
	const [excluded, setExcluded] = useState<ReadonlySet<string>>(new Set());
	// The choice is fixed when the person continues, including for replacement codes.
	const [sshHostIds, setSshHostIds] = useState<string[]>([]);
	const servers = useServerPhones(SERVER_PHONES_SINCE !== undefined);
	/** Keep removal callbacks stable as each server's list changes. */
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

	/** Both the list and the pairing step remove phones here. */
	const revoke = useCallback(async (deviceId: string, label: string) => {
		setRevoking(deviceId);
		setError(undefined);
		try {
			await removeHere(deviceId, label);
		} catch (cause) {
			if (alive.current) setError(String(cause));
			throw cause;
		} finally {
			await load();
			if (alive.current) setRevoking(undefined);
		}
	}, [load, removeHere]);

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

	const windows = detectDesktopPlatform() === "windows";
	const codes = useMemo<OneTimeCodes>(() => ({
		async draw(isOpen) {
			// Even an empty selection needs the phone's key for later access.
			const inviteSsh = !knownToHaveNoSshServers();
			const networks = inviteSsh ? await mobilePairingNetworks() : [];
			if (!isOpen()) return;
			try {
				return await hubPairingOffer(
					t("settings.hubRelay.defaultDeviceName"),
					preferredPairingAddress(networks),
					"",
					sshHostIds,
					inviteSsh,
				);
			} catch (cause) {
				if (isOpen() && pairingNeedsUpdate(String(cause))) setNeedsUpdate(true);
				throw cause;
			}
		},
		withdraw: hubCodeWithdraw,
		remove: revoke,
	}), [revoke, sshHostIds]);
	const pairingHere = body === "pair" && !missing && !pairingServer && !windows;
	const pairing = useOneTimeCode(pairingHere ? codes : undefined);
	const finishPairing = useCallback(() => {
		setExcluded(new Set());
		setStage(undefined);
	}, []);
	// A server disappeared or the hub stopped serving after a phone paired.
	// Return to the list when it comes back, without offering another code.
	useEffect(() => {
		if (stage === "pair" && !pairingHere && pairing.taken) {
			finishPairing();
			reload();
		}
	}, [stage, pairingHere, pairing.taken, finishPairing, reload]);
	const { drawing } = pairing;
	const busy = drawing === "drawing" || (drawing === "withdrawing" && changed);

	if (windows)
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
	const connectionNote = body !== "notice" && loaded && !readError && devices.length === 0 && !pairing.code && (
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
					onRevoke={({ device_id, label }) => {
						if (!revoking) void revoke(device_id, label).catch(() => {});
					}}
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
					pairing={pairing}
					missing={missing}
					onComputerOnly={sshHostIds.length ? () => setSshHostIds([]) : undefined}
					onShowUpdates={onShowUpdates}
					onBack={() => setStage(hasServers ? "servers" : undefined)}
					onDone={async () => {
						if (await load()) finishPairing();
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

function PairStep({
	total,
	pairing: { code, state, taken, failure, drawNew, drawAfter, removePhone },
	missing,
	onComputerOnly,
	onShowUpdates,
	onBack,
	onDone,
}: {
	total: number;
	pairing: ReturnType<typeof useOneTimeCode>;
	missing: boolean;
	onComputerOnly?: () => void;
	onShowUpdates?: () => void;
	onBack: () => void;
	onDone: () => void;
}) {
	const error = failure?.action === "draw" ? String(failure.cause) : undefined;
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
				{!changed && error === "phone_hub_one_time_codes_unsupported" ? (
					<MobileNotice
						sentence={t("settings.mobile.pair.updateBackend")}
						action={{
							label: t("settings.mobile.connection.useThisAppsBackend"),
							run: () => drawAfter(startCurrentBackend),
						}}
					/>
				) : !changed && error && pairingNeedsUpdate(error) ? (
					<RuntimeNotice details={error} onShowUpdates={onShowUpdates} onComputerOnly={onComputerOnly} />
				) : (
					<MobileNotice
						sentence={changed ? t("settings.mobile.pair.serversChanged") : t("settings.mobile.pair.failed")}
						details={error}
						action={changed ? undefined : { label: t("settings.mobile.pair.regenerate"), run: drawNew }}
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
				<ol
					className={cn(
						"flex min-w-[min(100%,14rem)] flex-1 list-none flex-col gap-6",
						taken && "opacity-50",
					)}
				>
					<Step index={1}>
						<p>{t("settings.mobile.pair.step1")}</p>
					</Step>
					<ScanStep />
					<Step index={3}>
						<p>{t("settings.mobile.pair.step3OneTime")}</p>
						{code && state.kind === "open" && (
							<p className="text-xs text-muted-foreground">
								{t("settings.mobile.pair.oneTime", { minutes: code.lifetimeMinutes })}
							</p>
						)}
					</Step>
				</ol>
				<PairingCodePanel code={code} state={state} onNew={drawNew} onRemove={removePhone} />
			</div>
			<div className="mt-auto flex items-center justify-between gap-4 pt-8">
				{/* A phone has used the code, so there is nothing to go back to. */}
				{taken ? <span /> : back}
				{taken ? (
					<Button size="lg" onClick={onDone}>
						{t("common.done")}
					</Button>
				) : code && state.kind === "open" ? (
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
