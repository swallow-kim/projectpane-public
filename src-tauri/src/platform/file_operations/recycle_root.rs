//! D1: one Windows request that recycles a window's roots. One
//! `IFileOperation` takes a `DeleteItem` per root and runs them in one
//! `PerformOperations`. Its progress sink, `RootSink`, lets Windows move only
//! a whole root into the Recycle Bin, and judges each root from what Windows
//! reports. A root it does not judge is left for the caller to hand over
//! again (`delete_tree::delete_roots_with`).
use super::{
    capture_source,
    delete_tree::{HR_CHANGED, HR_NOT_SUPPORTED},
    identity::recheck,
    recycle::in_recycle_bin,
    sink_state::shell_path,
};
use crate::domain::operations::{ItemStatus, OperationSource};
use std::{
    cell::{Cell, RefCell},
    fs, io,
    path::Path,
    ptr,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
};
use windows::{
    Win32::{
        Foundation::{E_ABORT, HWND},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{
            FOF_NO_CONNECTED_ELEMENTS, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_NOERRORUI,
            FOF_SILENT, FOF_WANTNUKEWARNING, FOFX_EARLYFAILURE, FOFX_NOCOPYHOOKS,
            FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IFileOperationProgressSink,
            IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName,
            TSF_DELETE_RECYCLE_IF_POSSIBLE,
        },
    },
    core::{HRESULT, HSTRING, PCWSTR, Ref, implement},
};

/// A root's judgement; `None`: Windows did not deal with this root.
pub(super) type Judgement = Option<(ItemStatus, i32)>;

/// Asks Windows, in one request, to move each of `roots` into the Recycle
/// Bin. Returns each root's judgement, in the order of `roots`, and the
/// HRESULT of `PerformOperations` (or of the step that failed before it).
/// The calling thread must be in an STA (`execute::Apartment`).
///
/// The owner window and flags are those of the Recycle actions in
/// `execute.rs`, plus `FOF_NOCONFIRMATION`: the app has already asked, and
/// without it Windows would ask again for every request. `FOF_WANTNUKEWARNING`
/// stays, so an item Windows cannot recycle still gets its warning, and
/// `PreDeleteItem` refuses to let it be deleted anyway.
pub(super) fn recycle_batch(
    roots: &[&OperationSource],
    owner: usize,
    cancel: &AtomicBool,
) -> (Vec<Judgement>, i32) {
    let (sink, state) = root_sink(roots);
    let result = state.with_cancel(cancel, || {
        // SAFETY: COM category 8: the caller's thread is an initialized STA;
        // every interface is created, used and released on it inside this
        // call, and the sink outlives the request it is advised on.
        unsafe { perform(&sink, &state, roots, owner) }
    });
    let hresult = match result {
        Ok(()) => 0,
        Err(error) => error.code().0,
    };
    (state.judgements(), hresult)
}

/// Queues a `DeleteItem` for each root and performs them. A root that cannot
/// be queued is judged here.
///
/// # Safety
/// The calling thread must be an initialized STA.
unsafe fn perform(
    sink: &IFileOperationProgressSink,
    state: &RootState,
    roots: &[&OperationSource],
    owner: usize,
) -> windows::core::Result<()> {
    // SAFETY: COM category 8: guaranteed by the caller; every HSTRING and
    // IShellItem stays live for the synchronous call that uses it, and the
    // advise cookie is released before the operation is.
    unsafe {
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        operation.SetOwnerWindow(HWND(owner as *mut _))?;
        operation.SetOperationFlags(
            FOF_NOERRORUI
                | FOFX_EARLYFAILURE
                | FOF_NO_CONNECTED_ELEMENTS
                | FOFX_NOCOPYHOOKS
                | FOF_NOCONFIRMMKDIR
                | FOF_SILENT
                | FOFX_RECYCLEONDELETE
                | FOF_WANTNUKEWARNING
                | FOF_NOCONFIRMATION,
        )?;
        let cookie = operation.Advise(sink)?;
        let mut queued = false;
        for (index, root) in roots.iter().enumerate() {
            let item: windows::core::Result<IShellItem> =
                SHCreateItemFromParsingName(&HSTRING::from(root.path.as_str()), None);
            match item.and_then(|item| operation.DeleteItem(&item, None)) {
                Ok(()) => queued = true,
                Err(error) => state.judge(index, unqueued(root, error.code())),
            }
        }
        let performed = if queued {
            operation.PerformOperations()
        } else {
            Ok(())
        };
        let _ = operation.Unadvise(cookie);
        performed
    }
}

/// A root Windows would not take: already gone, or failed with `error`.
fn unqueued(root: &OperationSource, error: HRESULT) -> (ItemStatus, i32) {
    if fs::symlink_metadata(&root.path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    {
        (ItemStatus::Skipped, 0)
    } else {
        (ItemStatus::Failed, error.0)
    }
}

/// The sink for one `recycle_batch` and the state it shares with its caller.
pub(super) fn root_sink(roots: &[&OperationSource]) -> (IFileOperationProgressSink, Rc<RootState>) {
    let state = Rc::new(RootState {
        roots: roots.iter().map(|&root| root.clone()).collect(),
        keys: roots.iter().map(|root| root.path.to_lowercase()).collect(),
        judged: RefCell::new(vec![None; roots.len()]),
        approved: RefCell::new(vec![false; roots.len()]),
        cancel: Cell::new(ptr::null()),
    });
    let sink = RootSink {
        state: Rc::clone(&state),
    };
    (sink.into(), state)
}

/// The judgement of a root from Windows' `PostDeleteItem`: `result`, and
/// the item's new location (`destination`). A failure is `Failed` with its
/// HRESULT. A success is `Changed` only when `RootSink` itself confirms the
/// root went to the Recycle Bin: the new location's canonical path is in it
/// (`in_bin`, which is `recycle::in_recycle_bin` outside tests), the item
/// there has the root's volume, file number and kind, and nothing is left at
/// the root's path. Anything else is `Unknown` with `result`.
pub(super) fn post_delete_judgement(
    root: &OperationSource,
    result: i32,
    destination: Option<&str>,
    in_bin: &dyn Fn(&str) -> bool,
) -> (ItemStatus, i32) {
    if result < 0 {
        return (ItemStatus::Failed, result);
    }
    let moved = destination
        .and_then(|path| capture_source(path).ok())
        .is_some_and(|actual| {
            in_bin(&actual.path)
                && (actual.kind, actual.volume, actual.file_index)
                    == (root.kind, root.volume, root.file_index)
        });
    let gone = fs::symlink_metadata(&root.path)
        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
    if moved && gone {
        (ItemStatus::Changed, 0)
    } else {
        (ItemStatus::Unknown, result)
    }
}

/// What a `RootSink` knows and has decided about its request's roots. Only
/// the STA thread that runs the request touches it.
pub(super) struct RootState {
    roots: Vec<OperationSource>,
    /// Each root's path, lower-cased, to match the paths Windows reports.
    keys: Vec<String>,
    judged: RefCell<Vec<Judgement>>,
    /// The roots `PreDeleteItem` let Windows delete. Only these take a
    /// judgement from `PostDeleteItem`.
    approved: RefCell<Vec<bool>>,
    /// The caller's cancel flag, lent by `with_cancel`; null outside it.
    cancel: Cell<*const AtomicBool>,
}

impl RootState {
    /// Runs `run` with `cancel` lent to the sink. Outside it the sink reads
    /// as cancelled, so a callback Windows made after the request returned
    /// would only refuse.
    pub fn with_cancel<R>(&self, cancel: &AtomicBool, run: impl FnOnce() -> R) -> R {
        /// Takes the flag back when `with_cancel` ends, even by a panic.
        struct Lent<'a>(&'a Cell<*const AtomicBool>);
        impl Drop for Lent<'_> {
            fn drop(&mut self) {
                self.0.set(ptr::null());
            }
        }
        self.cancel.set(cancel);
        let _lent = Lent(&self.cancel);
        run()
    }

    /// Each root's judgement so far, in order.
    pub fn judgements(&self) -> Vec<Judgement> {
        self.judged
            .try_borrow()
            .map_or_else(|_| vec![None; self.roots.len()], |judged| judged.clone())
    }

    fn cancelled(&self) -> bool {
        let flag = self.cancel.get();
        // SAFETY: the pointer is set only inside `with_cancel`, from a borrow
        // that lives for the whole call, and its guard sets it back to null
        // before that borrow ends, so a non-null pointer is a live flag.
        flag.is_null() || unsafe { &*flag }.load(Ordering::Acquire)
    }

    /// Records `judgement` for root `index`, unless it already has one.
    fn judge(&self, index: usize, judgement: (ItemStatus, i32)) {
        if let Ok(mut judged) = self.judged.try_borrow_mut()
            && let Some(slot) = judged.get_mut(index)
            && slot.is_none()
        {
            *slot = Some(judgement);
        }
    }

    /// The root `path` names (`true`), or else the root it is inside
    /// (`false`).
    fn find(&self, path: &str) -> Option<(usize, bool)> {
        let key = path.to_lowercase();
        if let Some(index) = self.keys.iter().position(|root| *root == key) {
            return Some((index, true));
        }
        self.keys
            .iter()
            .position(|root| Path::new(&key).starts_with(root))
            .map(|index| (index, false))
    }

    /// `PreDeleteItem`: lets Windows go on only for a whole root of this
    /// request, to be recycled, that is still the item that was chosen, and
    /// only while the cancel flag is off. A refusal for any reason but cancel
    /// judges the root it concerns.
    fn before(&self, flags: u32, item: &Ref<'_, IShellItem>) -> windows::core::Result<()> {
        if self.cancelled() {
            return Err(E_ABORT.into());
        }
        let path = shell_path(item).map_err(|_| windows::core::Error::from(E_ABORT))?;
        let Some((index, whole)) = self.find(&path) else {
            return Err(E_ABORT.into());
        };
        // Without the flag Windows would delete instead of recycling; a path
        // inside a root means it would delete the folder's items one by one.
        if !whole || flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            self.judge(index, (ItemStatus::Failed, HR_NOT_SUPPORTED));
            return Err(E_ABORT.into());
        }
        if recheck(&self.roots[index]).is_err() {
            self.judge(index, (ItemStatus::Failed, HR_CHANGED));
            return Err(E_ABORT.into());
        }
        if let Ok(mut approved) = self.approved.try_borrow_mut()
            && let Some(slot) = approved.get_mut(index)
        {
            *slot = true;
        }
        Ok(())
    }

    /// `PostDeleteItem`: judges an approved root from Windows' result.
    fn after(&self, item: &Ref<'_, IShellItem>, result: HRESULT, recycled: &Ref<'_, IShellItem>) {
        let Ok(path) = shell_path(item) else {
            return;
        };
        let Some((index, true)) = self.find(&path) else {
            return;
        };
        let approved = self
            .approved
            .try_borrow()
            .is_ok_and(|approved| approved.get(index) == Some(&true));
        if !approved {
            return;
        }
        let destination = shell_path(recycled).ok();
        self.judge(
            index,
            post_delete_judgement(
                &self.roots[index],
                result.0,
                destination.as_deref(),
                &in_recycle_bin,
            ),
        );
    }

    fn go_on(&self) -> windows::core::Result<()> {
        if self.cancelled() {
            return Err(E_ABORT.into());
        }
        Ok(())
    }
}

/// The progress sink of one `recycle_batch`, modelled on `sink::ProgressSink`.
/// The request only deletes, so every other kind of item is refused.
#[implement(IFileOperationProgressSink)]
struct RootSink {
    state: Rc<RootState>,
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for RootSink_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> {
        self.state.go_on()
    }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreRenameItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Err(E_ABORT.into())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Err(E_ABORT.into())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Err(E_ABORT.into())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreDeleteItem(&self, flags: u32, item: Ref<'_, IShellItem>) -> windows::core::Result<()> {
        self.state.before(flags, &item)
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        item: Ref<'_, IShellItem>,
        result: HRESULT,
        recycled: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        self.state.after(&item, result, &recycled);
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<'_, IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Err(E_ABORT.into())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        self.state.go_on()
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}
