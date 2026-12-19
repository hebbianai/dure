/**
 * 설정 → 모바일. Figma `dure-UI` 3326:87446(1/2) · 87594(2/2) · 87746(등록된 기기).
 *
 * # 무엇이 사라졌는지, 왜
 *
 * 이 자리에는 전송 계층의 조작반이 있었다 — 허브 켜기/끄기, 알릴 주소 고르기,
 * 릴레이 주소 입력과 등록 상태, 기기 이름 짓기, SSH 원격 로그인 자세와
 * `sshd_config` 처방, 페어링된 컴퓨터의 hmux 갱신. 그중 어느 것도 폰을 연결하려
 * 는 사람이 내려야 할 결정이 아니고, `hub_pairing_offer`가 이미 허브를 켜고
 * 릴레이에 등록될 때까지 기다린 뒤 제안을 돌려준다. 그래서 화면은 세 상태만
 * 남는다: 앱 받기 → 페어링 → 등록된 기기.
 *
 * # 왜 세 상태가 한 파일인지
 *
 * 셋이 같은 것 하나를 서로 다른 시점에서 말한다. 기기가 하나도 없으면
 * 마법사이고, 하나라도 있으면 목록이며, 목록에서 '다른 장치와 페어링'은 그
 * 마법사의 2단계로 바로 간다. 파일을 가르면 이 전이가 어느 쪽에도 없는 세
 * 번째 곳으로 밀려난다.
 *
 * # When the backend hosts the hub
 *
 * Once this app has handed its phone connection to the Dure backend, the
 * device list comes from there, and a failed read shows the failure instead
 * of the wizard. When phones cannot connect at all, one notice stands in for
 * the three states (`PhoneConnectionNotice`). `mobilePageBody` decides which.
 */

import { ArrowRight, TriangleAlert } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { useCopyFeedback } from "@/components/common/useCopyFeedback";
import { PageTitle } from "@/components/settings/PageTitle";
import { DeviceList } from "@/components/settings/PairedDeviceList";
import {
	MobileNotice,
	PhoneConnectionNotice,
} from "@/components/settings/PhoneConnectionNotice";
import { PairingCodePanel, QrPanel } from "@/components/settings/PairingCodePanel";
import {
	SentenceWithLink,
	Step,
	StepCounter,
} from "@/components/settings/PairingSteps";
import { ServerPairStep } from "@/components/settings/ServerPairStep";
import { ServerPhones, UnmatchedPhones } from "@/components/settings/ServerPhones";
import { StillBeingRemoved } from "@/components/settings/StillBeingRemoved";
import { usePairingCodeState } from "@/components/settings/usePairingCodeState";
import { useRemovals } from "@/components/settings/useRemovals";
import { useServerPhones } from "@/components/settings/useServerPhones";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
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
	preferredPairingAddress,
	type PushServiceLine,
	pushServiceLine,
} from "@/lib/settings/mobilePairing";
import { closeUnmatched, phoneRemoved, useAfterRemoval } from "@/lib/settings/afterRemoval";
import {
	anyMayConfirm,
	type PhoneServer,
	SERVER_PHONES_SINCE,
	serversToAsk,
	unmatchedPhones,
} from "@/lib/settings/serverPhones";
import { cn } from "@/lib/utils";

/**
 * 살아 있는 제안 하나.
 *
 * Without one-time codes `hub_pairing_offer`는 부를 때마다 **기기를 하나
 * 등록한다**. 그래서 제안은 페이지가 들고, 2단계를 다시 열어도 같은 것을
 * 그린다 — 단계마다 만들면 뒤로 갔다 오는 것만으로 아무도 쓰지 않은 기기가
 * 목록에 쌓인다.
 */
interface Offer extends PairingCode {
	matrix: QrMatrix;
	payload: string;
	/** How long a one-time code was good for when it was drawn. */
	lifetimeMinutes?: number;
}

export function MobileConnectivityPage({
	onShowBackend,
}: {
	/** Open one server's row in Settings → Backends. */
	onShowBackend?: (profileId: string) => void;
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
	const [offerError, setOfferError] = useState<string | undefined>();
	/** The phone app is from before one-time codes. `mintOffer` reads the ref,
	 *  for the reason `offerRef` gives. */
	const [olderApp, setOlderApp] = useState(false);
	const olderAppRef = useRef(false);
	/** The server a phone is being paired with, in place of this computer. */
	const [pairingServer, setPairingServer] = useState<PhoneServer | undefined>();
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
	const { removed: removedOne, closed } = useAfterRemoval();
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
	/** Whether the pairing step is on screen. A one-time code is good only
	 *  while it is ([`openPairing`]). */
	const pairing = useRef(false);
	/** The code of a step that was left, while it is taken back. */
	const leaving = useRef<Promise<void> | undefined>(undefined);

	/** How often the page asked for the list. */
	const loads = useRef(0);
	const load = useCallback(async () => {
		loads.current += 1;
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
	// The list lives where the hub does, so a handover reads it again.
	useEffect(() => {
		void load();
	}, [load, host.route]);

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
	const { read: readServer, expectChange } = servers;
	useEffect(() => {
		for (const [deviceId, asked] of askedOf.current) {
			const removal = removals.find((one) => one.deviceId === deviceId);
			if (removal && removal.left.length === 0 && removal.unsure === null) continue;
			askedOf.current.delete(deviceId);
			for (const { profileId } of asked) {
				expectChange(profileId);
				void readServer(profileId);
			}
		}
	}, [removals, readServer, expectChange]);

	/**
	 * 제안 하나를 만든다.
	 *
	 * `replace`가 참이면 앞서 만든 제안을 먼저 거둔다. 옛 종류의 코드는 그 기기를
	 * 지운다 — 코드 재생성은 새 기기를 하나 더 등록하는 일이고, 지우지 않으면
	 * 아무도 쓰지 않은 기기가 목록에 남는다. A one-time code is taken back only
	 * if nobody used it: a phone that did stays, and the page shows it instead
	 * of a new code. One whose drawing outlasts the step goes back unseen. 이미
	 * 살아 있는 제안이 있고 바꾸라고 하지 않았으면 아무 일도 하지 않는다.
	 */
	const mintOffer = useCallback(async (replace = false) => {
		if (minting.current) return;
		if (offerRef.current && !replace) return;
		minting.current = true;
		if (leaving.current) {
			await leaving.current;
			// A phone had used it: the page shows that phone, not another code.
			if (offerRef.current) {
				minting.current = false;
				return;
			}
		}
		setOfferError(undefined);
		const previous = offerRef.current?.deviceId;
		const previousOneTime = offerRef.current?.endsAt !== undefined;
		const oneTime = ONE_TIME_CODES_SINCE !== undefined && !olderAppRef.current;
		setOffer(undefined);
		try {
			if (previous && previousOneTime) {
				if ((await hubCodeWithdraw(previous)) === "redeemed") {
					// Another object, so the page looks for that phone again also
					// where it had stopped.
					if (offerRef.current) offerRef.current = { ...offerRef.current, used: true };
					if (alive.current) setOffer(offerRef.current);
					return;
				}
			} else if (previous) {
				await removeHere(previous);
			}
			// Only once it no longer works here, so another try takes back the same.
			offerRef.current = undefined;
			const networks = await mobilePairingNetworks();
			if (!alive.current || (oneTime && !pairing.current)) return;
			const asked = momentNow();
			const made = await hubPairingOffer(
				t("settings.hubRelay.defaultDeviceName"),
				preferredPairingAddress(networks),
				// 빈 문자열이면 백엔드가 기본 릴레이를 쓴다. 고를 것이 하나뿐이라
				// 화면에서 묻지 않는다.
				"",
				oneTime,
			);
			const answered = momentNow();
			const matrix = await mobilePairingQr(made.payload);
			const left = made.redeemable_for_ms;
			if (left !== null && !pairing.current) {
				// Not waited for: back on the step, the person gets another at once.
				void hubCodeWithdraw(made.device_id).catch(() => {});
				return;
			}
			if (!alive.current) return;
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
			setOffer(offerRef.current);
		} catch (cause) {
			if (alive.current) {
				// A one-time code may be gone already, so its QR does not come back.
				if (!previousOneTime) setOffer(offerRef.current);
				setOfferError(String(cause));
			}
		} finally {
			minting.current = false;
		}
	}, [removeHere]);

	/**
	 * The pairing step is on screen until the returned function runs: the
	 * person went back or finished, or the dialog closed. Then nobody needs the
	 * one-time code any more, but whoever saw it could still use it, or only
	 * its SSH invite. So it is taken back, unless a phone has used it. The
	 * other kind's device is on the list, where the person can remove it.
	 */
	const openPairing = useCallback(() => {
		pairing.current = true;
		void mintOffer();
		return () => {
			pairing.current = false;
			const code = offerRef.current;
			if (code?.endsAt === undefined) return;
			offerRef.current = undefined;
			setOffer(undefined);
			leaving.current = (async () => {
				try {
					if ((await hubCodeWithdraw(code.deviceId)) === "redeemed") {
						// Back on this step, the person sees the phone that used it.
						offerRef.current = code;
						setOffer(code);
					}
				} catch {
					// The app takes it back itself once its time is up.
				} finally {
					leaving.current = undefined;
				}
			})();
		};
	}, [mintOffer]);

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
				phoneRemoved();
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

	const here =
		servers.certificate !== undefined && loaded && readError === undefined
			? { certificate: servers.certificate, phones: devices }
			: undefined;
	// A phone confirms by itself, as it comes to this computer.
	const waits = here !== undefined && anyMayConfirm(servers.rows, here);
	useEffect(() => {
		if (!waits) return;
		// Nobody asked for it, so a read that fails says nothing: the next one may
		// work, and the list from before stays.
		const look = () => {
			const before = loads.current;
			return hubDevices().then(
				(paired) => {
					// One the page asked for meanwhile knows better, as after a removal.
					if (alive.current && loads.current === before) setDevices(paired);
				},
				() => {},
			);
		};
		const reading = setInterval(() => void look(), CONNECTION_READ_MS);
		return () => clearInterval(reading);
	}, [waits]);
	// A server's list follows the end of a removal (`askedOf`).
	const goingToo = new Set([...removals.map(({ deviceId }) => deviceId), ...askedOf.current.keys()]);

	const removalRows = removals.map((removal) => ({
		removal,
		retry: () => hubRemovalRetry(removal.deviceId),
		stop: () => hubRemovalStop(removal.deviceId),
	}));

	const body = mobilePageBody({
		host,
		stage,
		loaded,
		deviceCount: devices.length,
		readFailed: readError !== undefined,
	});

	if (pairingServer)
		return (
			<>
				<PageTitle title={t("settings.mobilePairing.title")} />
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

	return (
		<>
			<PageTitle title={t("settings.mobilePairing.title")} desc={t("settings.mobile.subtitle")}>
				{body !== "notice" && <PushServiceNote route={host.route} />}
				{body !== "notice" && loaded && !readError && devices.length === 0 && !offer && (
					<ConnectionOffNote route={host.route} />
				)}
			</PageTitle>
			{host.notice && <PhoneConnectionNotice notice={host.notice} />}
			{body !== "notice" && body !== "readFailed" && (error ?? readError) && (
				<ErrorText className="text-sm">{error ?? readError}</ErrorText>
			)}
			{body === "notice" || body === "loading" ? null : body === "readFailed" ? (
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
					onAdd={() => setStage("pair")}
					onRevoke={revoke}
					revoking={revoking}
				/>
			) : body === "install" ? (
				<InstallStep onContinue={() => setStage("pair")} />
			) : (
				<PairStep
					offer={offer}
					error={offerError}
					olderApp={olderApp}
					onOpen={openPairing}
					onNew={() => void mintOffer(true)}
					onRemove={revoke}
					onOlderApp={(older) => {
						if (minting.current) return;
						olderAppRef.current = older;
						setOlderApp(older);
						void mintOffer(true);
					}}
					onBack={() => setStage(devices.length > 0 ? undefined : "install")}
					onDone={async () => {
						if (!(await load())) return;
						// The user finishes after confirming the connection on the phone.
						offerRef.current = undefined;
						setOffer(undefined);
						setStage(undefined);
					}}
				/>
			)}
			<StillBeingRemoved rows={removalRows} />
			{/* Whatever this computer's own list says: a phone on a server doesn't
			    depend on it. */}
			{SERVER_PHONES_SINCE !== undefined && body !== "pair" && body !== "loading" && (
				<>
					<UnmatchedPhones
						servers={
							here && removedOne
								? unmatchedPhones(goingToo, servers.rows, here).filter(
										({ server }) => !closed.has(server.profileId),
									)
								: []
						}
						onClose={({ profileId }) => closeUnmatched(profileId)}
					/>
					<ServerPhones
						servers={servers}
						here={here}
						// A code names this computer's own hub, which has to be put right
						// first: the notice above says how.
						onPair={body === "notice" ? undefined : setPairingServer}
						onShowBackend={onShowBackend}
					/>
				</>
			)}
		</>
	);
}

/**
 * Where phone alerts go, under the page's description, said only when it
 * isn't the official push service (`pushServiceLine`): a custom service as a
 * quiet note, a file that can't be used as the one fault. The person writes
 * that file and the app only reads it, so there is nothing to edit here. Read
 * again when the hub that serves the phones moves.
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
	return <p className="text-sm text-muted-foreground">{t("settings.mobile.connectionOff")}</p>;
}

/** 1/2 — 앱 받기. QR은 고른 플랫폼의 설치 페이지를 나른다. */
function InstallStep({ onContinue }: { onContinue: () => void }) {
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
			<div className="flex flex-col gap-2.5 pt-6">
				<StepCounter index={1} total={2} />
				<h3 className="text-xl leading-[26px] font-semibold text-foreground">
					{t("settings.mobile.install.heading")}
				</h3>
			</div>
			<div className="flex flex-wrap items-start gap-10 pt-4">
				<ol className="flex min-w-[min(100%,18rem)] flex-1 list-none flex-col gap-6">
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
			<div className="mt-auto flex justify-end pt-8">
				<Button size="lg" className="h-10 px-8" onClick={onContinue}>
					{t("settings.mobile.install.pairCta")}
					<ArrowRight data-icon="inline-end" />
				</Button>
			</div>
		</>
	);
}

/** 2/2 — 페어링 코드. 제안은 페이지가 들고, 이 단계는 그것을 그린다. */
function PairStep({
	offer,
	error,
	olderApp,
	onOpen,
	onNew,
	onOlderApp,
	onRemove,
	onBack,
	onDone,
}: {
	offer: Offer | undefined;
	error: string | undefined;
	/** The person asked for the code of an older phone app. */
	olderApp: boolean;
	/** The step is on screen, until the function it returns runs. */
	onOpen: () => () => void;
	/** Draw another code. */
	onNew: () => void;
	onOlderApp: (older: boolean) => void;
	/** Remove the phone that used the code; a new code follows. */
	onRemove: (device: PairedDevice) => void;
	onBack: () => void;
	onDone: () => void;
}) {
	// 없을 때만 만든다 — 뒤로 갔다 돌아온 것은 새 코드를 달라는 뜻이 아니다.
	// One-time codes were taken back on the way out, so this draws another.
	useEffect(() => onOpen(), [onOpen]);

	const state = usePairingCodeState(offer);
	// A backend may draw the other kind than the one asked for.
	const oneTime = offer
		? offer.endsAt !== undefined
		: ONE_TIME_CODES_SINCE !== undefined && !olderApp;
	const taken = state.kind === "used" || state.kind === "paired";
	// A one-time code's device appears when a phone redeems it. The other
	// kind's is there from the start, so only the phone can confirm that it
	// saved the connection.
	const canFinish = oneTime ? taken : offer !== undefined;

	return (
		<>
			<div className="flex flex-col gap-2.5 pt-6">
				<StepCounter index={2} total={2} />
				<h3 className="text-xl leading-[26px] font-semibold text-foreground">
					{t("settings.mobile.pair.heading")}
				</h3>
				<p className="text-sm text-muted-foreground">{t("settings.mobile.pair.desc")}</p>
			</div>
			<div className="flex flex-wrap items-start gap-10 pt-4">
				{/* Once a phone has used the code the steps are behind the person, and
				    asking for another kind of code would remove that phone. */}
				<ol
					className={cn(
						"flex min-w-[min(100%,18rem)] flex-1 list-none flex-col gap-6",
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
					<Step index={2}>
						<p className="flex flex-wrap items-center gap-1.5">
							<span className="rounded-md border border-border bg-muted px-2 py-0.5 text-xs font-medium text-foreground">
								{t("settings.mobile.pair.scanButton")}
							</span>
							{t("settings.mobile.pair.step2")}
						</p>
					</Step>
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
					{error && <ErrorText className="text-sm">{error}</ErrorText>}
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
			<div className="mt-auto flex justify-between pt-8">
				{/* A phone has used the code, so there is nothing to go back to. */}
				{taken ? (
					<span />
				) : (
					<Button variant="ghost" size="lg" onClick={onBack}>
						<ArrowRight data-icon="inline-start" className="rotate-180" />
						{t("common.back")}
					</Button>
				)}
				<Button size="lg" disabled={!canFinish} onClick={onDone}>
					{t("common.done")}
				</Button>
			</div>
		</>
	);
}
