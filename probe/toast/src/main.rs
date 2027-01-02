// Shows one notification and prints every event Windows sends about it. Throwaway.
use std::{ffi::c_void, time::{Duration, Instant}};
use windows::core::{implement, Interface, Ref, BOOL, GUID, HSTRING, IInspectable, IUnknown, PCWSTR};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::*;
use windows::Win32::Foundation::CLASS_E_NOAGGREGATION;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Notifications::*;
const CLASS: GUID = GUID::from_u128(0x6f0d8a52_3b1e_4c57_9a41_7d1f20c4b9e3);
#[implement(INotificationActivationCallback)]
struct Callback;
impl INotificationActivationCallback_Impl for Callback_Impl {
    fn Activate(&self, app: &PCWSTR, args: &PCWSTR, _: *const NOTIFICATION_USER_INPUT_DATA, _: u32) -> windows::core::Result<()> {
        unsafe { println!("event com-activate {} [{}]", app.to_string().unwrap_or_default(), args.to_string().unwrap_or_default()) };
        Ok(())
    }
}
#[implement(IClassFactory)]
struct Factory;
impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<'_, IUnknown>, id: *const GUID, object: *mut *mut c_void) -> windows::core::Result<()> {
        if outer.is_some() { return Err(CLASS_E_NOAGGREGATION.into()); }
        let made: IUnknown = Callback.into();
        unsafe { made.query(id, object).ok() }
    }
    fn LockServer(&self, _: BOOL) -> windows::core::Result<()> { Ok(()) }
}

/// A Start menu entry that names the program, as Dure's installer writes it.
fn start_menu_entry(app: &str, class: bool) -> windows::core::Result<()> {
    use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_AppUserModel_ToastActivatorCLSID};
    use windows::Win32::System::Com::StructuredStorage::*;
    use windows::Win32::System::Variant::{VARENUM, VT_CLSID, VT_LPWSTR};
    use windows::Win32::UI::Shell::{IShellLinkW, PropertiesSystem::IPropertyStore, ShellLink};
    fn value(vt: VARENUM, inner: PROPVARIANT_0_0_0) -> std::mem::ManuallyDrop<PROPVARIANT> {
        std::mem::ManuallyDrop::new(PROPVARIANT { Anonymous: PROPVARIANT_0 { Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 { vt, wReserved1: 0, wReserved2: 0, wReserved3: 0, Anonymous: inner }) } })
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(std::env::current_exe().unwrap().as_os_str()))?;
        // Dure's own picture on the Start menu entry.
        if let Some(icon) = std::env::var_os("PROBE_ICON") { link.SetIconLocation(&HSTRING::from(icon.as_os_str()), 0)?; }
        let store: IPropertyStore = link.cast()?;
        let mut words: Vec<u16> = app.encode_utf16().chain([0]).collect();
        store.SetValue(&PKEY_AppUserModel_ID, &*value(VT_LPWSTR, PROPVARIANT_0_0_0 { pwszVal: windows::core::PWSTR(words.as_mut_ptr()) }))?;
        let mut id = CLASS;
        if class { store.SetValue(&PKEY_AppUserModel_ToastActivatorCLSID, &*value(VT_CLSID, PROPVARIANT_0_0_0 { puuid: &mut id }))?; }
        store.Commit()?;
        let folder = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap()).join(r"Microsoft\Windows\Start Menu\Programs").join(format!("{app}.lnk"));
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(folder.as_os_str()), true)
    }
}
fn show(app: &str, n: u32) -> windows::core::Result<ToastNotification> {
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(format!("<toast><visual><binding template=\"ToastGeneric\"><text>Probe {n}</text><text>Click me</text></binding></visual></toast>")))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    toast.SetTag(&HSTRING::from(format!("t{n}")))?; toast.SetGroup(&HSTRING::from("g"))?;
    let began = Instant::now();
    toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, _| { println!("event {n} activated at {:?}", began.elapsed()); Ok(()) }))?;
    toast.Dismissed(&TypedEventHandler::<ToastNotification, ToastDismissedEventArgs>::new(move |_, args| { println!("event {n} dismissed at {:?} {:?}", began.elapsed(), args.as_ref().map(|a| a.Reason())); Ok(()) }))?;
    toast.Failed(&TypedEventHandler::<ToastNotification, ToastFailedEventArgs>::new(move |_, args| { println!("event {n} failed {:?}", args.as_ref().map(|a| a.ErrorCode())); Ok(()) }))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app))?.Show(&toast)?;
    println!("shown {n}"); Ok(toast)
}
fn main() -> windows::core::Result<()> {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let app = if mode.contains("reg") { "probe.toast.plain".to_owned() } else { "probe.toast.link".to_owned() };
    let com = mode.contains("com");
    if mode.contains("prepare") { unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? }; return start_menu_entry(&app, com); }
    if com {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        let factory: IClassFactory = Factory.into();
        unsafe { CoRegisterClassObject(&CLASS, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE)? };
    }
    let mut kept = vec![show(&app, 1)?];
    if mode.contains("two") { std::thread::sleep(Duration::from_secs(12)); kept.push(show(&app, 2)?); }
    std::thread::sleep(Duration::from_secs(70)); drop(kept); Ok(())
}
