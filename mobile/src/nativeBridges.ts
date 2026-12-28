import type { BiometricBridge } from "./biometricLock";
import type { ScannerBridge } from "./scanner";

/**
 * 카메라 플러그인은 필요할 때만 불러온다.
 *
 * 정적 import를 하지 않는 이유: 이 플러그인은 Android/iOS 전용이고, 데스크탑
 * 빌드와 jsdom 테스트에서는 존재하지 않는 명령을 가리킨다. 화면을 여는 것만으로
 * 그 모듈이 평가되면, 카메라를 쓰지도 않는 경로가 없는 것 때문에 무너진다.
 */
export async function cameraBridge(): Promise<ScannerBridge> {
  const plugin = await import("@tauri-apps/plugin-barcode-scanner");
  return {
    checkPermissions: () => plugin.checkPermissions(),
    requestPermissions: () => plugin.requestPermissions(),
    scan: (options) =>
      plugin.scan({
        formats: options.formats as never,
        windowed: options.windowed,
      }),
    cancel: () => plugin.cancel(),
  };
}

/** The biometric plugin, loaded only when the screen needs it — same reason as `cameraBridge`. */
export async function biometricBridge(): Promise<BiometricBridge> {
  const plugin = await import("@tauri-apps/plugin-biometric");
  return {
    checkStatus: () => plugin.checkStatus(),
    authenticate: (reason, options) => plugin.authenticate(reason, options),
  };
}
