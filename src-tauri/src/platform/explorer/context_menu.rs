//! Opt-in Shell menu. COM interfaces and HWND/HMENU never cross threads: `show`
//! and `warm` run on the `menu_host` thread, which owns the OLE apartment.
use super::{Pidl, ShellSelection, native_error};
use crate::domain::{Fault, FaultCode};
use std::{
    cell::RefCell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_SUCCESS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT,
            SetLastError, WPARAM,
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{
            Shell::{
                CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX,
                IContextMenu, IContextMenu2, IContextMenu3, IShellFolder, SEE_MASK_NOASYNC,
                SEE_MASK_UNICODE, SHBindToObject, SHBindToParent,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{Interface, PCSTR, PCWSTR},
};

pub(super) const FIRST_COMMAND: u32 = 1;
pub(super) const LAST_COMMAND: u32 = 0x7fff;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuPhase {
    Preparing,
    Tracking,
    Invoking,
    Invoked,
    Cancelled,
    Inactive,
    Failed,
}

#[derive(Default)]
pub struct MenuSession {
    active: AtomicBool,
    cancelled: AtomicBool,
    tracking_window: Mutex<Option<usize>>,
}
impl MenuSession {
    pub fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }
    pub fn begin(self: &Arc<Self>) -> Result<MenuLease, Fault> {
        self.active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Fault::new(FaultCode::Busy))?;
        self.cancelled.store(false, Ordering::Release);
        Ok(MenuLease(Arc::clone(self)))
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        // Hold the handle registration lock until PostMessage has copied it.
        // Unregistration precedes HWND destruction, preventing stale-handle use.
        let registered = self
            .tracking_window
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(window) = *registered {
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(window as *mut _)),
                    WM_CANCELMODE,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }
}
pub struct MenuLease(Arc<MenuSession>);
impl MenuLease {
    pub(super) fn cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }
}
impl Drop for MenuLease {
    fn drop(&mut self) {
        self.0.active.store(false, Ordering::Release);
    }
}

/// Hands menu messages to the extension that made the menu.
#[derive(Clone)]
pub(super) struct Forwarder {
    menu2: Option<IContextMenu2>,
    menu3: Option<IContextMenu3>,
}
impl Forwarder {
    pub(super) fn new(menu: &IContextMenu) -> Self {
        Self {
            menu2: menu.cast().ok(),
            menu3: menu.cast().ok(),
        }
    }
    /// The extension's answer; none when it does not handle the message.
    pub(super) fn send(&self, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        if let Some(menu) = &self.menu3 {
            let mut result = LRESULT(0);
            // SAFETY: the menu is alive and `result` outlives the call.
            if unsafe { menu.HandleMenuMsg2(message, w, l, Some(&mut result)) }.is_ok() {
                return Some(result);
            }
        }
        let menu = self.menu2.as_ref().filter(|_| message != WM_MENUCHAR)?;
        // SAFETY: the menu is alive for the call.
        unsafe { menu.HandleMenuMsg(message, w, l) }
            .is_ok()
            .then_some(LRESULT(0))
    }
}
thread_local! { static FORWARDER: RefCell<Option<Forwarder>> = const { RefCell::new(None) }; }
struct ForwardGuard;
impl ForwardGuard {
    fn new(menu: &IContextMenu) -> Self {
        FORWARDER.with(|slot| {
            *slot.borrow_mut() = Some(Forwarder::new(menu));
        });
        Self
    }
}
impl Drop for ForwardGuard {
    fn drop(&mut self) {
        FORWARDER.with(|slot| slot.borrow_mut().take());
    }
}
fn forwards(message: u32) -> bool {
    matches!(
        message,
        WM_INITMENUPOPUP | WM_UNINITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR
    )
}
unsafe extern "system" fn menu_window(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_CANCELMODE || message == WM_CLOSE {
        let _ = unsafe { EndMenu() };
        return LRESULT(0);
    }
    if forwards(message) {
        // Clone before calling COM: an extension can dispatch nested messages.
        let interfaces =
            FORWARDER.with(|slot| slot.try_borrow().ok().and_then(|value| value.clone()));
        if let Some(result) = interfaces.and_then(|menu| menu.send(message, w, l)) {
            return result;
        }
    }
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

struct OwnerWindow {
    hwnd: HWND,
    instance: HINSTANCE,
    class: Vec<u16>,
}
impl OwnerWindow {
    fn new(parent: Option<HWND>, point: POINT) -> Result<Self, Fault> {
        let instance = HINSTANCE(unsafe { GetModuleHandleW(None) }.map_err(native_error)?.0);
        let class: Vec<_> = format!("ProjectPaneShellMenu-{}", unsafe { GetCurrentThreadId() })
            .encode_utf16()
            .chain([0])
            .collect();
        let descriptor = WNDCLASSW {
            lpfnWndProc: Some(menu_window),
            hInstance: instance,
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        if unsafe { RegisterClassW(&descriptor) } == 0 {
            return Err(Fault::new(FaultCode::IoError));
        }
        let result = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                PCWSTR(class.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                point.x,
                point.y,
                1,
                1,
                parent,
                None,
                Some(instance),
                None,
            )
        };
        match result {
            Ok(hwnd) => Ok(Self {
                hwnd,
                instance,
                class,
            }),
            Err(error) => {
                let _ = unsafe { UnregisterClassW(PCWSTR(class.as_ptr()), Some(instance)) };
                Err(native_error(error))
            }
        }
    }
}
impl Drop for OwnerWindow {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.hwnd) };
        let _ = unsafe { UnregisterClassW(PCWSTR(self.class.as_ptr()), Some(self.instance)) };
    }
}
pub(super) struct Popup(pub(super) HMENU);
impl Drop for Popup {
    fn drop(&mut self) {
        let _ = unsafe { DestroyMenu(self.0) };
    }
}
struct Tracking<'a>(&'a MenuSession);
impl<'a> Tracking<'a> {
    fn new(session: &'a MenuSession, window: HWND) -> Self {
        *session
            .tracking_window
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(window.0 as usize);
        Self(session)
    }
}
impl Drop for Tracking<'_> {
    fn drop(&mut self) {
        self.0
            .tracking_window
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
    }
}

fn context(paths: &[String], owner: HWND) -> Result<IContextMenu, Fault> {
    if paths.len() > 128 {
        return Err(Fault::new(FaultCode::ResourceLimit));
    }
    let selection = ShellSelection::new(paths)?;
    let folder: IShellFolder =
        unsafe { SHBindToParent(selection.items[0].0, None) }.map_err(native_error)?;
    unsafe { folder.GetUIObjectOf(owner, &selection.children(), None) }.map_err(native_error)
}

/// The menu Windows shows for the empty space of the open folder `path`.
fn background_context(path: &str, owner: HWND) -> Result<IContextMenu, Fault> {
    let folder = Pidl::parse(path)?;
    // SAFETY: the absolute PIDL stays alive for the call; a null parent binds
    // from the desktop. The folder object keeps its own copy.
    let folder: IShellFolder =
        unsafe { SHBindToObject(None, folder.0, None) }.map_err(native_error)?;
    // SAFETY: the owner is null or a live window of this thread.
    unsafe { folder.CreateViewObject(owner) }.map_err(native_error)
}
fn populate(menu: &IContextMenu) -> Result<(Popup, u32), Fault> {
    let popup = Popup(unsafe { CreatePopupMenu() }.map_err(native_error)?);
    // No CMF_CANRENAME: inline Shell rename has no view callback in this host.
    let result =
        unsafe { menu.QueryContextMenu(popup.0, 0, FIRST_COMMAND, LAST_COMMAND, CMF_NORMAL) };
    result.ok().map_err(native_error)?;
    let count = (result.0 as u32) & 0xffff;
    if count == 0 || count > LAST_COMMAND || unsafe { GetMenuItemCount(Some(popup.0)) } <= 0 {
        return Err(Fault::new(FaultCode::InvalidState));
    }
    Ok((popup, count))
}
fn command_offset(command: u32, count: u32) -> Result<Option<u16>, Fault> {
    if command == 0 {
        return Ok(None);
    }
    if !(FIRST_COMMAND..=LAST_COMMAND).contains(&command) || command - FIRST_COMMAND >= count {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    Ok(Some((command - FIRST_COMMAND) as u16))
}
/// `directory` is null or a NUL-terminated folder the command starts in; it
/// must outlive the returned value.
pub(super) fn invocation(
    owner: HWND,
    point: POINT,
    offset: u16,
    directory: PCWSTR,
) -> CMINVOKECOMMANDINFOEX {
    CMINVOKECOMMANDINFOEX {
        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: SEE_MASK_UNICODE | SEE_MASK_NOASYNC | CMIC_MASK_PTINVOKE,
        hwnd: owner,
        lpVerb: PCSTR(offset as usize as *const u8),
        lpVerbW: PCWSTR(offset as usize as *const u16),
        lpDirectoryW: directory,
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: point,
        ..Default::default()
    }
}

/// What `show` displays a menu for.
pub(super) enum MenuSource {
    /// A menu `prepare` built for the selection.
    Prepared(Parked),
    /// The selected items, all in one folder.
    Items(Vec<String>),
    /// The empty space of an open folder.
    Background(String),
}

/// A populated Shell menu that is not shown. Fields drop in order: the popup,
/// the message forwarder, then the menu.
struct Built {
    popup: Popup,
    count: u32,
    _forwarder: ForwardGuard,
    menu: IContextMenu,
}

/// Builds the Shell menu for `paths`: `context` and `populate`, no display.
fn build(paths: &[String], owner: HWND) -> Result<Built, Fault> {
    #[cfg(test)]
    BUILDS.with(|count| count.set(count.get() + 1));
    populated(context(paths, owner)?)
}

/// As `build`, for the empty space of the folder `path`.
fn build_background(path: &str, owner: HWND) -> Result<Built, Fault> {
    populated(background_context(path, owner)?)
}

fn populated(menu: IContextMenu) -> Result<Built, Fault> {
    let forwarder = ForwardGuard::new(&menu);
    let (popup, count) = populate(&menu)?;
    Ok(Built {
        popup,
        count,
        _forwarder: forwarder,
        menu,
    })
}

/// Held by a test while it builds real menus. They load the extensions installed
/// on this computer, and some cannot be loaded by two threads at once: Beyond
/// Compare 5.2.8 then hangs or ends the process. The app has one such thread.
#[cfg(test)]
pub(super) fn one_menu_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static MENUS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    MENUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
thread_local! { static BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// Menus `build` started on this thread.
#[cfg(test)]
pub(super) fn builds() -> usize {
    BUILDS.with(std::cell::Cell::get)
}

/// A built Shell menu kept unshown on the `menu_host` thread for a later show
/// of the same selection. It leaves the single forwarder slot free; `show`
/// installs a forwarder for it when it displays it. Fields drop in order: the
/// popup, then the menu.
pub(super) struct Parked {
    popup: Popup,
    count: u32,
    menu: IContextMenu,
}

impl Built {
    fn park(self) -> Parked {
        let Built {
            popup,
            count,
            _forwarder,
            menu,
        } = self;
        drop(_forwarder);
        Parked { popup, count, menu }
    }
}

impl Parked {
    fn unpark(self) -> Built {
        let forwarder = ForwardGuard::new(&self.menu);
        Built {
            popup: self.popup,
            count: self.count,
            _forwarder: forwarder,
            menu: self.menu,
        }
    }
}

/// Builds the Shell menu for `paths` and keeps it unshown for `show`. No
/// owner window, as for `warm`: nothing is shown or invoked here.
pub(super) fn prepare(paths: &[String]) -> Result<Parked, Fault> {
    build(paths, HWND::default()).map(Built::park)
}

/// Builds the Shell menu for `path` and discards it unshown, so the Shell
/// extensions it loads stay loaded for the next real menu. No owner window:
/// `GetUIObjectOf` takes a null owner, and nothing is shown or invoked.
pub(super) fn warm(path: String) -> Result<(), Fault> {
    build(&[path], HWND::default()).map(drop)
}

/// Call on the `menu_host` thread. Returning true means InvokeCommand accepted
/// the request, not that an extension's external work completed successfully.
/// A `MenuSource::Prepared` menu is shown as it is; any other is built here.
pub(super) fn show(
    lease: MenuLease,
    parent: usize,
    source: MenuSource,
    phase: impl Fn(MenuPhase),
) -> Result<bool, Fault> {
    let session = &lease.0;
    let parent = HWND(parent as *mut _);
    if !unsafe { IsWindow(Some(parent)) }.as_bool() {
        return Err(Fault::new(FaultCode::InvalidState));
    }
    if session.cancelled.load(Ordering::Acquire) {
        return Ok(false);
    }
    if unsafe { GetForegroundWindow() } != parent {
        phase(MenuPhase::Inactive);
        return Ok(false);
    }
    let mut rect = RECT::default();
    unsafe { GetWindowRect(parent, &mut rect) }.map_err(native_error)?;
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.map_err(native_error)?;
    if point.x < rect.left || point.x >= rect.right || point.y < rect.top || point.y >= rect.bottom
    {
        point = POINT {
            x: rect.left + (rect.right - rect.left) / 2,
            y: rect.top + (rect.bottom - rect.top) / 2,
        };
    }
    let owner = OwnerWindow::new(Some(parent), point)?;
    phase(MenuPhase::Preparing);
    let (built, directory) = match source {
        MenuSource::Prepared(prepared) => (prepared.unpark(), None),
        MenuSource::Items(paths) => (build(&paths, owner.hwnd)?, None),
        // Explorer starts a background command in the open folder.
        MenuSource::Background(path) => (build_background(&path, owner.hwnd)?, Some(wide(&path))),
    };
    display(
        session,
        &built,
        directory.as_deref(),
        parent,
        &owner,
        point,
        &phase,
    )
}

pub(super) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Shows a built menu with `TrackPopupMenuEx` and invokes the chosen command.
fn display(
    session: &MenuSession,
    built: &Built,
    directory: Option<&[u16]>,
    parent: HWND,
    owner: &OwnerWindow,
    point: POINT,
    phase: &impl Fn(MenuPhase),
) -> Result<bool, Fault> {
    if session.cancelled.load(Ordering::Acquire) {
        return Ok(false);
    }
    if unsafe { GetForegroundWindow() } != parent {
        phase(MenuPhase::Inactive);
        return Ok(false);
    }
    let _ = unsafe { ShowWindow(owner.hwnd, SW_SHOWNOACTIVATE) };
    // SAFETY: `owner.hwnd` is the live owner window created on this thread.
    let granted = unsafe { SetForegroundWindow(owner.hwnd) }.as_bool();
    if let Some(outcome) = foreground_outcome(granted, phase) {
        return outcome;
    }
    let command = {
        let _tracking = Tracking::new(session, owner.hwnd);
        if session.cancelled.load(Ordering::Acquire) {
            0
        } else {
            phase(MenuPhase::Tracking);
            unsafe { SetLastError(ERROR_SUCCESS) };
            let command = unsafe {
                TrackPopupMenuEx(
                    built.popup.0,
                    (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                    point.x,
                    point.y,
                    owner.hwnd,
                    None,
                )
            }
            .0 as u32;
            if command == 0 && unsafe { GetLastError() } != ERROR_SUCCESS {
                return Err(Fault::new(FaultCode::IoError));
            }
            command
        }
    };
    // Return focus only when it is still ours; never pull it from another app.
    if unsafe { GetForegroundWindow() } == owner.hwnd {
        let _ = unsafe { SetForegroundWindow(parent) };
    }
    let Some(offset) = command_offset(command, built.count)? else {
        return Ok(false);
    };
    if session.cancelled.load(Ordering::Acquire) || !unsafe { IsWindow(Some(parent)) }.as_bool() {
        return Ok(false);
    }
    let directory = directory.map_or(PCWSTR::null(), |path| PCWSTR(path.as_ptr()));
    let info = invocation(parent, point, offset, directory);
    invoke_chosen(phase, || {
        // SAFETY: `info` and the directory it names outlive the call, and `built.menu` is the menu this offset came from.
        unsafe {
            built.menu.InvokeCommand(
                (&info as *const CMINVOKECOMMANDINFOEX).cast::<CMINVOKECOMMANDINFO>(),
            )
        }
        .map_err(native_error)
    })
}

/// Reports `Invoking` before `invoke` runs so a host that dies mid-command is
/// distinguishable from one that never got that far.
pub(super) fn invoke_chosen(
    phase: &impl Fn(MenuPhase),
    invoke: impl FnOnce() -> Result<(), Fault>,
) -> Result<bool, Fault> {
    phase(MenuPhase::Invoking);
    invoke()?;
    Ok(true)
}

/// A refused foreground request means the window is no longer ours to use:
/// the menu is inactive, not an error. `None` means carry on.
fn foreground_outcome(granted: bool, phase: &impl Fn(MenuPhase)) -> Option<Result<bool, Fault>> {
    if granted {
        return None;
    }
    phase(MenuPhase::Inactive);
    Some(Ok(false))
}

#[cfg(test)]
mod tests {
    use super::super::OleApartment;
    use super::*;
    #[test]
    fn invoking_phase_is_reported_before_the_command_runs() {
        let seen = std::cell::RefCell::new(Vec::new());
        let phase = |p| seen.borrow_mut().push(p);
        let at_invoke = std::cell::Cell::new(0);
        let result = invoke_chosen(&phase, || {
            at_invoke.set(seen.borrow().len());
            Ok(())
        });
        assert_eq!(result, Ok(true));
        assert_eq!(*seen.borrow(), [MenuPhase::Invoking]);
        assert_eq!(at_invoke.get(), 1);
        let failed = invoke_chosen(&|_| {}, || Err(Fault::new(FaultCode::IoError)));
        assert_eq!(failed, Err(Fault::new(FaultCode::IoError)));
    }

    #[test]
    fn invoking_serializes_as_invoking() {
        assert_eq!(
            serde_json::to_string(&MenuPhase::Invoking).unwrap(),
            "\"invoking\""
        );
    }

    #[test]
    fn foreground_refusal_is_inactive_not_busy() {
        let seen = std::cell::RefCell::new(Vec::new());
        let phase = |p| seen.borrow_mut().push(p);
        assert_eq!(foreground_outcome(false, &phase), Some(Ok(false)));
        assert_eq!(*seen.borrow(), [MenuPhase::Inactive]);
        assert_eq!(foreground_outcome(true, &phase), None);
        assert_eq!(seen.borrow().len(), 1);
    }

    #[test]
    fn cancellation_and_command_offsets_never_invoke_an_unselected_verb() {
        assert_eq!(command_offset(0, 4).unwrap(), None);
        assert_eq!(command_offset(1, 4).unwrap(), Some(0));
        assert_eq!(command_offset(4, 4).unwrap(), Some(3));
        assert!(command_offset(5, 4).is_err());
        assert!(command_offset(u32::MAX, 4).is_err());
        let info = invocation(HWND::default(), POINT { x: -20, y: 30 }, 3, PCWSTR::null());
        assert_eq!(info.lpVerb.0 as usize, 3);
        assert_eq!(info.lpVerbW.0 as usize, 3);
        assert_ne!(info.fMask & SEE_MASK_NOASYNC, 0);
        assert!(forwards(WM_INITMENUPOPUP) && forwards(WM_MENUCHAR));
        assert!(!forwards(WM_COMMAND));
    }
    #[test]
    fn session_excludes_duplicates_and_preserves_cancellation_until_cleanup() {
        let session = Arc::new(MenuSession::default());
        let lease = session.begin().unwrap();
        assert!(session.active());
        assert!(session.begin().is_err());
        session.cancel();
        assert!(session.cancelled.load(Ordering::Acquire));
        drop(lease);
        assert!(!session.active());
        let next = session.begin().unwrap();
        assert!(!session.cancelled.load(Ordering::Acquire));
        drop(next);
    }
    #[test]
    fn cancellation_targets_only_the_registered_owned_window() {
        std::thread::spawn(|| {
            let session = Arc::new(MenuSession::default());
            let lease = session.begin().unwrap();
            let owner = OwnerWindow::new(None, POINT::default()).unwrap();
            let tracking = Tracking::new(&session, owner.hwnd);
            session.cancel();
            let mut message = MSG::default();
            assert!(
                unsafe {
                    PeekMessageW(
                        &mut message,
                        Some(owner.hwnd),
                        WM_CANCELMODE,
                        WM_CANCELMODE,
                        PM_REMOVE,
                    )
                }
                .as_bool()
            );
            assert_eq!(message.hwnd, owner.hwnd);
            drop(tracking);
            session.cancel();
            assert!(
                !unsafe {
                    PeekMessageW(
                        &mut message,
                        Some(owner.hwnd),
                        WM_CANCELMODE,
                        WM_CANCELMODE,
                        PM_REMOVE,
                    )
                }
                .as_bool()
            );
            drop(owner);
            drop(lease);
            assert!(!session.active());
        })
        .join()
        .unwrap();
    }
    #[test]
    fn folder_background_menu_builds_without_display_or_invocation() {
        let _alone = one_menu_at_a_time();
        std::thread::spawn(|| {
            let _ole = OleApartment::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let folder = root.path().join("한글 빈 폴더");
            std::fs::create_dir(&folder).unwrap();
            let owner = OwnerWindow::new(None, POINT::default()).unwrap();
            let built = build_background(folder.to_str().unwrap(), owner.hwnd).unwrap();
            assert!(built.count > 0);
            assert!(unsafe { GetMenuItemCount(Some(built.popup.0)) } > 0);
            drop(built);
            let missing = root.path().join("missing");
            assert!(build_background(missing.to_str().unwrap(), owner.hwnd).is_err());
            assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        })
        .join()
        .unwrap();
    }
    #[test]
    fn native_shell_menu_builds_for_unicode_multi_selection_without_display_or_invocation() {
        let _alone = one_menu_at_a_time();
        std::thread::spawn(|| {
            let _ole = OleApartment::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let paths: Vec<_> = ["한글 첫 번째.txt", "second.txt"]
                .into_iter()
                .map(|name| {
                    let path = root.path().join(name);
                    std::fs::write(&path, b"owned fixture").unwrap();
                    path.to_str().unwrap().to_owned()
                })
                .collect();
            let owner = OwnerWindow::new(None, POINT::default()).unwrap();
            let window = owner.hwnd;
            let menu = context(&paths, window).unwrap();
            let forwarder = ForwardGuard::new(&menu);
            let (popup, count) = populate(&menu).unwrap();
            assert!(count > 0);
            assert!(unsafe { GetMenuItemCount(Some(popup.0)) } > 0);
            // No TrackPopupMenu or InvokeCommand, no interactive clipboard access.
            drop(popup);
            drop(forwarder);
            drop(menu);
            drop(owner);
            assert!(!unsafe { IsWindow(Some(window)) }.as_bool());
            for path in paths {
                assert_eq!(std::fs::read(path).unwrap(), b"owned fixture");
            }
        })
        .join()
        .unwrap();
    }
}
