//! Clipboard transfer objects carrying a ProjectPane marker format.

use super::{
    OleApartment, ShellSelection, current_clipboard_object, format, get_clipboard_object,
    native_error, retry_clipboard_open, same_clipboard_sequence, set_and_flush_clipboard,
};
use crate::domain::{Fault, FaultCode};
use serde::Serialize;
use std::{
    cell::Cell,
    sync::{Mutex, PoisonError},
};
use windows::{
    Win32::{
        Foundation::{
            CLIPBRD_E_CANT_OPEN, DV_E_CLIPFORMAT, DV_E_FORMATETC, DV_E_TYMED, HGLOBAL, S_OK,
        },
        System::{
            Com::{IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL},
            DataExchange::{
                CloseClipboard, GetClipboardData, GetClipboardSequenceNumber,
                IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{OleFlushClipboard, OleSetClipboard, ReleaseStgMedium},
        },
        UI::Shell::SHCreateDataObject,
    },
    core::{HRESULT, PCWSTR, w},
};

pub const MARKER_FORMAT: PCWSTR = w!("ProjectPane.Transfer");
const CF_HDROP: u16 = 15;

/// Whoever puts something there needs the clipboard once more to make what it has
/// promised. Nobody else of this app keeps it open meanwhile.
static IN_USE: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DropIntent {
    Unspecified,
    Copy,
    Move,
    Link,
}

impl DropIntent {
    fn effect(self) -> Option<u32> {
        match self {
            Self::Unspecified => None,
            Self::Copy => Some(1),
            Self::Move => Some(2),
            Self::Link => Some(4),
        }
    }
}

// A marker is a lowercase hyphenated UUID: 8-4-4-4-12 hex digits.
pub fn valid_marker(marker: &str) -> bool {
    marker.len() == 36
        && marker.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
        })
}

fn register(name: PCWSTR) -> Result<u16, Fault> {
    // SAFETY: format names are static NUL-terminated strings.
    match unsafe { RegisterClipboardFormatW(name) } {
        0 => Err(Fault::new(FaultCode::IoError)),
        id => u16::try_from(id).map_err(|_| Fault::new(FaultCode::IoError)),
    }
}

fn preferred_drop_effect() -> Result<u16, Fault> {
    register(w!("Preferred DropEffect"))
}

// The object takes ownership of the HGLOBAL only when SetData succeeds.
fn set_bytes(object: &IDataObject, id: u16, bytes: &[u8]) -> Result<(), Fault> {
    // SAFETY: a movable allocation of the requested size; released below on failure.
    let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.map_err(native_error)?;
    let mut medium = STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: handle },
        ..Default::default()
    };
    // SAFETY: the handle was just allocated and is not shared.
    let pointer = unsafe { GlobalLock(handle) };
    if pointer.is_null() {
        // SAFETY: the medium still owns the allocation.
        unsafe { ReleaseStgMedium(&mut medium) };
        return Err(Fault::new(FaultCode::IoError));
    }
    // SAFETY: the locked block holds at least bytes.len() bytes and does not overlap.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast::<u8>(), bytes.len()) };
    // SAFETY: balances the GlobalLock above.
    let _ = unsafe { GlobalUnlock(handle) };
    // SAFETY: the object is alive; with fRelease=TRUE it owns the medium on success.
    let result = unsafe { object.SetData(&format(id), &medium, true) };
    if result.is_err() {
        // SAFETY: on failure ownership stayed with this function.
        unsafe { ReleaseStgMedium(&mut medium) };
    }
    result.map_err(native_error)
}

// Ok(None) when the object does not offer the format. Reads at most `limit` bytes.
// Strict reads treat only DV_E_FORMATETC as absent; other failures and a
// non-HGLOBAL medium are errors, so an unreadable value cannot pass as missing.
fn get_bytes(
    object: &IDataObject,
    id: u16,
    limit: usize,
    strict: bool,
) -> Result<Option<Vec<u8>>, Fault> {
    let absent: &[HRESULT] = if strict {
        &[DV_E_FORMATETC]
    } else {
        &[DV_E_FORMATETC, DV_E_CLIPFORMAT, DV_E_TYMED]
    };
    // SAFETY: the object is alive and the FORMATETC is fully initialized.
    let mut medium = match unsafe { object.GetData(&format(id)) } {
        Ok(medium) => medium,
        Err(error) if absent.contains(&error.code()) => return Ok(None),
        Err(error) => return Err(native_error(error)),
    };
    let result = (|| {
        if medium.tymed != TYMED_HGLOBAL.0 as u32 {
            return if strict {
                Err(Fault::new(FaultCode::InvalidRequest))
            } else {
                Ok(None)
            };
        }
        // SAFETY: tymed says the union holds an HGLOBAL.
        let handle = unsafe { medium.u.hGlobal };
        // SAFETY: the handle is owned by the medium until it is released below.
        let size = unsafe { GlobalSize(handle) }.min(limit);
        // SAFETY: as above.
        let pointer = unsafe { GlobalLock(handle) };
        if pointer.is_null() {
            return Err(Fault::new(FaultCode::IoError));
        }
        // SAFETY: the locked block holds at least `size` bytes.
        let bytes = unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size) }.to_vec();
        // SAFETY: balances the GlobalLock above.
        let _ = unsafe { GlobalUnlock(handle) };
        Ok(Some(bytes))
    })();
    // SAFETY: the medium was returned by GetData and is released exactly once.
    unsafe { ReleaseStgMedium(&mut medium) };
    result
}

pub(crate) fn transfer_object(
    paths: &[String],
    marker: &str,
    intent: DropIntent,
) -> Result<IDataObject, Fault> {
    if !valid_marker(marker) {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    let object: IDataObject = if paths.is_empty() {
        // SAFETY: no PIDLs are passed; the Shell creates an empty data object.
        unsafe { SHCreateDataObject(None, None, None) }.map_err(native_error)?
    } else {
        let selection = ShellSelection::new(paths)?;
        let children = selection.children();
        // SAFETY: parent and child PIDLs stay alive until the Shell copies them.
        unsafe { SHCreateDataObject(Some(selection.parent.0), Some(&children), None) }
            .map_err(native_error)?
    };
    let mut bytes = marker.as_bytes().to_vec();
    bytes.push(0);
    set_bytes(&object, register(MARKER_FORMAT)?, &bytes)?;
    if let Some(effect) = intent.effect() {
        set_bytes(&object, preferred_drop_effect()?, &effect.to_le_bytes())?;
    }
    Ok(object)
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardState {
    pub sequence: u32,
    pub marker: Option<String>,
    pub files: bool,
    pub intent: DropIntent,
}

// Moves are taken only from a cut this app asked for; links are never followed.
pub fn intent_gate(intent: DropIntent, accept_cut: bool) -> Result<(), Fault> {
    match intent {
        DropIntent::Unspecified | DropIntent::Copy => Ok(()),
        DropIntent::Move if accept_cut => Ok(()),
        DropIntent::Move | DropIntent::Link => Err(Fault::new(FaultCode::InvalidRequest)),
    }
}

// A zero sequence number means this window station denies clipboard access.
pub fn sequence_or_denied(sequence: u32) -> Result<u32, Fault> {
    match sequence {
        0 => Err(Fault::new(FaultCode::AccessDenied)),
        sequence => Ok(sequence),
    }
}

/// Reads only the window-station change counter, never clipboard content.
pub fn current_sequence() -> Result<u32, Fault> {
    // SAFETY: reading the sequence number has no preconditions.
    sequence_or_denied(unsafe { GetClipboardSequenceNumber() })
}

// The number can still advance after this returns (observed); it is not the final clipboard number.
fn publish(paths: &[String], marker: &str, intent: DropIntent) -> Result<u32, Fault> {
    if !valid_marker(marker) {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    let _alone = IN_USE.lock().unwrap_or_else(PoisonError::into_inner);
    let _ole = OleApartment::new()?;
    let object = transfer_object(paths, marker, intent)?;
    let sequence = Cell::new(0);
    // Flush renders formats before this thread and its data object go away.
    set_and_flush_clipboard(
        || {
            // SAFETY: the data object is alive and owned by this OLE apartment.
            unsafe { OleSetClipboard(&object) }?;
            // SAFETY: reading the sequence number has no preconditions.
            sequence.set(unsafe { GetClipboardSequenceNumber() });
            Ok(())
        },
        // SAFETY: this thread set the clipboard object inside the live apartment.
        || unsafe { OleFlushClipboard() },
        || current_clipboard_object(&object),
        // SAFETY: reading the sequence number has no preconditions.
        || same_clipboard_sequence(sequence.get(), unsafe { GetClipboardSequenceNumber() }),
        std::thread::sleep,
    )
    .map_err(native_error)?;
    // The flush itself advances the number; report the one that stays.
    current_sequence()
}

pub fn publish_copy(paths: Vec<String>, marker: &str) -> Result<u32, Fault> {
    publish(&paths, marker, DropIntent::Copy)
}

pub fn publish_cut_marker(marker: &str) -> Result<u32, Fault> {
    publish(&[], marker, DropIntent::Unspecified)
}

// Reads the marker, the effect and whether files are offered; never the file list.
pub fn read_state() -> Result<ClipboardState, Fault> {
    let sequence = current_sequence()?;
    let _ole = OleApartment::new()?;
    let object = get_clipboard_object()?;
    state_of(&object, sequence)
}

fn state_of(object: &IDataObject, sequence: u32) -> Result<ClipboardState, Fault> {
    Ok(ClipboardState {
        sequence,
        marker: read_marker(object)?,
        files: offers(object, CF_HDROP),
        intent: read_intent(object)?,
    })
}

/// What is on the clipboard while nobody can put something else there.
trait Content {
    fn sequence(&self) -> u32;
    fn offers(&self, format: u16) -> bool;
    /// At most `limit` bytes. A program that has only promised them makes them
    /// now, which raises the number.
    fn bytes(&self, format: u16, limit: usize) -> Result<Vec<u8>, Fault>;
}

/// The clipboard. Others cannot open it as long as this is there.
struct Opened;

impl Opened {
    /// As long as its number is `chosen`.
    fn new(chosen: u32) -> Result<Self, Fault> {
        // SAFETY: reading the sequence number has no preconditions.
        let is_chosen = || same_clipboard_sequence(chosen, unsafe { GetClipboardSequenceNumber() });
        // Another program only has it open for a moment.
        // SAFETY: this thread closes it again when the result goes away.
        let open = || unsafe { OpenClipboard(None) }.map_err(|_| CLIPBRD_E_CANT_OPEN.into());
        match retry_clipboard_open(open, is_chosen, std::thread::sleep) {
            Ok(()) => Ok(Self),
            Err(_) if !is_chosen() => Err(Fault::new(FaultCode::StaleRequest)),
            Err(error) => Err(native_error(error)),
        }
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: this thread has opened it.
        let _ = unsafe { CloseClipboard() };
    }
}

impl Content for Opened {
    fn sequence(&self) -> u32 {
        // SAFETY: reading the sequence number has no preconditions.
        unsafe { GetClipboardSequenceNumber() }
    }

    fn offers(&self, format: u16) -> bool {
        // SAFETY: this has no preconditions.
        unsafe { IsClipboardFormatAvailable(format.into()) }.is_ok()
    }

    fn bytes(&self, format: u16, limit: usize) -> Result<Vec<u8>, Fault> {
        // SAFETY: this thread has opened the clipboard, which keeps the memory.
        let handle = unsafe { GetClipboardData(format.into()) }.map_err(native_error)?;
        let handle = HGLOBAL(handle.0);
        // SAFETY: as above.
        let size = unsafe { GlobalSize(handle) }.min(limit);
        if size == 0 {
            return Ok(Vec::new());
        }
        // SAFETY: as above.
        let pointer = unsafe { GlobalLock(handle) };
        if pointer.is_null() {
            return Err(Fault::new(FaultCode::IoError));
        }
        // SAFETY: the locked block holds at least `size` bytes.
        let bytes = unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size) }.to_vec();
        // SAFETY: balances the GlobalLock above.
        let _ = unsafe { GlobalUnlock(handle) };
        Ok(bytes)
    }
}

/// The same for files that go to a server, which are only collected later. They
/// are the ones that somebody has chosen when the clipboard had the number
/// `chosen`. A program that has only promised them makes their list now, and the
/// number that it has after this stays.
pub fn read_chosen_state(chosen: u32) -> Result<ClipboardState, Fault> {
    let _alone = IN_USE.lock().unwrap_or_else(PoisonError::into_inner);
    chosen_state(&Opened::new(chosen)?, chosen)
}

fn chosen_state(content: &impl Content, chosen: u32) -> Result<ClipboardState, Fault> {
    if !same_clipboard_sequence(chosen, content.sequence()) {
        return Err(Fault::new(FaultCode::StaleRequest));
    }
    let bytes = |format, limit| match content.offers(format) {
        true => content.bytes(format, limit).map(Some),
        false => Ok(None),
    };
    let files = bytes(CF_HDROP, 0)?.is_some();
    let marker = bytes(register(MARKER_FORMAT)?, MARKER_BYTES)?;
    let effect = bytes(preferred_drop_effect()?, EFFECT_BYTES)?;
    Ok(ClipboardState {
        sequence: content.sequence(),
        marker: marker_in(marker),
        files,
        intent: intent_in(effect)?,
    })
}

// Shell data objects answer S_FALSE for formats they lack, so only S_OK means offered.
pub(crate) fn offers(object: &IDataObject, format_id: u16) -> bool {
    // SAFETY: the object is alive and the FORMATETC is fully initialized.
    let result = unsafe { object.QueryGetData(&format(format_id)) };
    result == S_OK
}

/// A valid marker is 36 bytes plus NUL; anything longer is not ours.
const MARKER_BYTES: usize = 64;
const EFFECT_BYTES: usize = 4;

pub(crate) fn read_marker(object: &IDataObject) -> Result<Option<String>, Fault> {
    let bytes = get_bytes(object, register(MARKER_FORMAT)?, MARKER_BYTES, false)?;
    Ok(marker_in(bytes))
}

fn marker_in(bytes: Option<Vec<u8>>) -> Option<String> {
    let bytes = bytes?;
    let text = bytes.split(|byte| *byte == 0).next().unwrap_or_default();
    std::str::from_utf8(text)
        .ok()
        .filter(|marker| valid_marker(marker))
        .map(str::to_owned)
}

pub(crate) fn read_intent(object: &IDataObject) -> Result<DropIntent, Fault> {
    let effect = preferred_drop_effect()?;
    intent_in(get_bytes(object, effect, EFFECT_BYTES, true)?)
}

fn intent_in(bytes: Option<Vec<u8>>) -> Result<DropIntent, Fault> {
    let Some(bytes) = bytes else {
        return Ok(DropIntent::Unspecified);
    };
    let bytes: [u8; 4] = bytes
        .try_into()
        .map_err(|_| Fault::new(FaultCode::InvalidRequest))?;
    intent_from_effect(u32::from_le_bytes(bytes))
}

/// Reads the effect as DROPEFFECT flags: File Explorer's copy offers COPY|LINK.
/// A source that allows copy is copied; the app never signals a move back.
fn intent_from_effect(effect: u32) -> Result<DropIntent, Fault> {
    const COPY: u32 = 1;
    const MOVE: u32 = 2;
    const LINK: u32 = 4;
    if effect == 0 || effect & !(COPY | MOVE | LINK) != 0 {
        Err(Fault::new(FaultCode::InvalidRequest))
    } else if effect & COPY != 0 {
        Ok(DropIntent::Copy)
    } else if effect & MOVE != 0 {
        Ok(DropIntent::Move)
    } else {
        Ok(DropIntent::Link)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::explorer::{OleApartment, visit_clipboard_paths};
    use std::{
        cell::RefCell,
        collections::HashMap,
        sync::{Arc, Mutex, mpsc},
        time::Duration,
    };
    use windows::Win32::{
        Foundation::{E_NOTIMPL, OLE_E_ADVISENOTSUPPORTED, S_FALSE},
        System::{
            Com::{
                FORMATETC, IAdviseSink, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, TYMED_NULL,
            },
            Ole::OleGetClipboard,
        },
        UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW},
    };
    use windows::core::{BOOL, Ref, implement};

    const MARKER: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

    /// What was asked of an object, and about which format.
    type Asked = Arc<Mutex<Vec<(&'static str, u16)>>>;

    // Offers CF_HDROP for one real file and answers the drop-effect format with a
    // chosen failure or an empty (TYMED_NULL) medium; other formats are absent.
    #[implement(IDataObject)]
    struct EffectSource {
        effect: Option<HRESULT>,
        drop: Vec<u8>,
        asked: Asked,
    }

    impl IDataObject_Impl for EffectSource_Impl {
        fn GetData(&self, format: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
            // SAFETY: COM passes a valid FORMATETC for the duration of the call.
            let id = unsafe { (*format).cfFormat };
            self.asked.lock().unwrap().push(("get", id));
            if id == CF_HDROP {
                // SAFETY: a movable allocation the caller releases with the medium.
                let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, self.drop.len()) }?;
                // SAFETY: the handle was just allocated and is not shared.
                let pointer = unsafe { GlobalLock(handle) };
                assert!(!pointer.is_null());
                // SAFETY: the locked block holds drop.len() bytes and does not overlap.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.drop.as_ptr(),
                        pointer.cast::<u8>(),
                        self.drop.len(),
                    )
                };
                // SAFETY: balances the GlobalLock above.
                let _ = unsafe { GlobalUnlock(handle) };
                return Ok(STGMEDIUM {
                    tymed: TYMED_HGLOBAL.0 as u32,
                    u: STGMEDIUM_0 { hGlobal: handle },
                    ..Default::default()
                });
            }
            if id != preferred_drop_effect().unwrap() {
                return Err(DV_E_FORMATETC.into());
            }
            match self.effect {
                Some(error) => Err(error.into()),
                None => Ok(STGMEDIUM {
                    tymed: TYMED_NULL.0 as u32,
                    ..Default::default()
                }),
            }
        }
        fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn QueryGetData(&self, format: *const FORMATETC) -> HRESULT {
            // SAFETY: COM passes a valid FORMATETC for the duration of the call.
            let id = unsafe { (*format).cfFormat };
            self.asked.lock().unwrap().push(("query", id));
            if id == CF_HDROP { S_OK } else { S_FALSE }
        }
        fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, _: *mut FORMATETC) -> HRESULT {
            E_NOTIMPL
        }
        fn SetData(
            &self,
            _: *const FORMATETC,
            _: *const STGMEDIUM,
            _: BOOL,
        ) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn EnumFormatEtc(&self, _: u32) -> windows::core::Result<IEnumFORMATETC> {
            Err(E_NOTIMPL.into())
        }
        fn DAdvise(
            &self,
            _: *const FORMATETC,
            _: u32,
            _: Ref<IAdviseSink>,
        ) -> windows::core::Result<u32> {
            Err(OLE_E_ADVISENOTSUPPORTED.into())
        }
        fn DUnadvise(&self, _: u32) -> windows::core::Result<()> {
            Err(OLE_E_ADVISENOTSUPPORTED.into())
        }
        fn EnumDAdvise(&self) -> windows::core::Result<IEnumSTATDATA> {
            Err(OLE_E_ADVISENOTSUPPORTED.into())
        }
    }

    // Offers one real file, which goes away with the directory.
    fn one_file(effect: Option<HRESULT>) -> (IDataObject, tempfile::TempDir) {
        let (object, dir, _) = one_file_that_tells(effect);
        (object, dir)
    }

    /// The same, with what was asked of it.
    fn one_file_that_tells(effect: Option<HRESULT>) -> (IDataObject, tempfile::TempDir, Asked) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        // DROPFILES: pFiles=20, pt, fNC, fWide=1, then a double-NUL-terminated wide list.
        let mut drop = [20u32, 0, 0, 0, 1]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect::<Vec<u8>>();
        for unit in file.to_str().unwrap().encode_utf16().chain([0, 0]) {
            drop.extend(unit.to_le_bytes());
        }
        let asked = Asked::default();
        let source = EffectSource {
            effect,
            drop,
            asked: asked.clone(),
        };
        (source.into(), dir, asked)
    }

    /// A program can take long to make a list of many files. So a paste on this PC
    /// asks for it once, when it collects them.
    #[test]
    fn a_paste_on_this_pc_asks_for_the_list_of_files_only_once() {
        let marker = register(MARKER_FORMAT).unwrap();
        let effect = preferred_drop_effect().unwrap();
        let (object, _dir, asked) = one_file_that_tells(Some(DV_E_FORMATETC));

        let state = state_of(&object, 7).unwrap();

        assert_eq!((state.sequence, state.files), (7, true));
        let looked = [("get", marker), ("query", CF_HDROP), ("get", effect)];
        assert_eq!(*asked.lock().unwrap(), looked);

        asked.lock().unwrap().clear();
        let mut count = 0;
        crate::platform::explorer::visit_object_paths(&object, true, |_| {
            count += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 1);
        let taken = [("get", effect), ("get", CF_HDROP)];
        assert_eq!(*asked.lock().unwrap(), taken);
    }

    // Runs the paste path over one real file; returns how many paths it accepted.
    fn paste(effect: Option<HRESULT>) -> Result<usize, FaultCode> {
        let (object, _dir) = one_file(effect);
        let mut count = 0;
        crate::platform::explorer::visit_object_paths(&object, true, |_| {
            count += 1;
            Ok(())
        })
        .map(|()| count)
        .map_err(|fault| fault.code)
    }

    #[test]
    fn paste_accepts_files_when_the_effect_is_missing() {
        assert_eq!(paste(Some(DV_E_FORMATETC)), Ok(1));
    }

    #[test]
    fn paste_refuses_an_effect_in_a_non_hglobal_medium() {
        assert_eq!(paste(None), Err(FaultCode::InvalidRequest));
    }

    #[test]
    fn paste_refuses_an_effect_that_fails_with_tymed_or_clipformat() {
        assert_eq!(paste(Some(DV_E_TYMED)), Err(FaultCode::IoError));
        assert_eq!(paste(Some(DV_E_CLIPFORMAT)), Err(FaultCode::IoError));
    }

    /// Takes the files that were there when the number was 12, while the clipboard
    /// changes at one of the moments.
    fn paste_chosen(changes_at: Option<&str>, chosen: Option<u32>) -> Result<(), FaultCode> {
        let (object, _dir) = one_file(Some(DV_E_FORMATETC));
        let number = Cell::new(12);
        let at = |moment| {
            if changes_at == Some(moment) {
                number.set(13);
            }
        };
        at("before the object is taken");
        let take = || {
            at("while the object is taken");
            Ok(object)
        };
        let visit = |_| {
            at("while the list is read");
            Ok(())
        };
        crate::platform::explorer::visit_chosen_paths(take, || number.get(), true, chosen, visit)
            .map_err(|fault| fault.code)
    }

    #[test]
    fn a_paste_never_takes_what_came_to_the_clipboard_after_the_choice() {
        assert_eq!(paste_chosen(None, Some(12)), Ok(()));
        for moment in [
            "before the object is taken",
            "while the object is taken",
            "while the list is read",
        ] {
            let stale = Err(FaultCode::StaleRequest);
            assert_eq!(paste_chosen(Some(moment), Some(12)), stale, "{moment}");
            // Nobody has chosen anything by a number.
            assert_eq!(paste_chosen(Some(moment), None), Ok(()), "{moment}");
        }
    }

    /// A clipboard with what some program has put there. It raises the number when
    /// it makes what it has only promised.
    struct Promised {
        number: Cell<u32>,
        data: HashMap<u16, Option<Vec<u8>>>,
        made: RefCell<Vec<u16>>,
    }

    impl Content for Promised {
        fn sequence(&self) -> u32 {
            self.number.get()
        }
        fn offers(&self, format: u16) -> bool {
            self.data.contains_key(&format)
        }
        fn bytes(&self, format: u16, limit: usize) -> Result<Vec<u8>, Fault> {
            if !self.made.borrow().contains(&format) {
                self.made.borrow_mut().push(format);
                self.number.set(self.number.get() + 1);
            }
            let data = self.data.get(&format).cloned().flatten();
            let mut data = data.ok_or_else(|| Fault::new(FaultCode::IoError))?;
            data.truncate(limit);
            Ok(data)
        }
    }

    fn promised(data: &[(u16, Option<&[u8]>)]) -> Promised {
        let data = data
            .iter()
            .map(|(format, data)| (*format, data.map(Vec::from)));
        Promised {
            number: Cell::new(12),
            data: data.collect(),
            made: RefCell::default(),
        }
    }

    #[test]
    fn files_for_a_server_have_the_number_that_stays_once_their_list_is_made() {
        let marker = register(MARKER_FORMAT).unwrap();
        let effect = preferred_drop_effect().unwrap();
        let text = format!("{MARKER}\0");
        for (data, has_marker, intent, sequence) in [
            (
                vec![(CF_HDROP, Some(&b"list"[..]))],
                false,
                DropIntent::Unspecified,
                13,
            ),
            (
                vec![
                    (CF_HDROP, Some(&b"list"[..])),
                    (marker, Some(text.as_bytes())),
                    (effect, Some(&[5, 0, 0, 0][..])),
                ],
                true,
                DropIntent::Copy,
                15,
            ),
        ] {
            let content = promised(&data);
            let state = chosen_state(&content, 12).unwrap();
            assert!(content.made.borrow().contains(&CF_HDROP));
            assert_eq!(state.marker.as_deref(), has_marker.then_some(MARKER));
            assert_eq!((state.files, state.intent), (true, intent));
            assert_eq!(state.sequence, sequence);
        }
    }

    #[test]
    fn a_clipboard_without_files_is_told_for_a_server_too() {
        let marker = register(MARKER_FORMAT).unwrap();
        let text = format!("{MARKER}\0");
        let content = promised(&[(marker, Some(text.as_bytes()))]);
        let state = chosen_state(&content, 12).unwrap();
        assert_eq!(
            (state.files, state.marker.as_deref()),
            (false, Some(MARKER))
        );
        assert!(!content.made.borrow().contains(&CF_HDROP));
    }

    /// Something else has come there since somebody has pressed the keys.
    #[test]
    fn nothing_is_made_for_a_server_once_the_clipboard_has_changed() {
        let content = promised(&[(CF_HDROP, Some(b"list"))]);
        for chosen in [0, 11, 13] {
            let changed = chosen_state(&content, chosen).unwrap_err();
            assert_eq!(changed.code, FaultCode::StaleRequest);
        }
        assert!(content.made.borrow().is_empty());
    }

    /// Without them nobody would know whether it is a copy or a cut.
    #[test]
    fn what_is_promised_for_a_server_and_not_given_is_a_fault() {
        let effect = preferred_drop_effect().unwrap();
        for data in [
            vec![(CF_HDROP, None)],
            vec![(CF_HDROP, Some(&b"list"[..])), (effect, None)],
        ] {
            let failed = chosen_state(&promised(&data), 12).unwrap_err();
            assert_eq!(failed.code, FaultCode::IoError);
        }
    }

    #[test]
    fn a_missing_effect_is_unspecified() {
        let object: IDataObject = EffectSource {
            effect: Some(DV_E_FORMATETC),
            drop: Vec::new(),
            asked: Asked::default(),
        }
        .into();
        assert_eq!(read_intent(&object).unwrap(), DropIntent::Unspecified);
    }

    #[test]
    fn transfer_object_round_trips_marker_and_copy_intent() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let _ole = OleApartment::new().unwrap();
        let object = transfer_object(
            &[file.to_string_lossy().into_owned()],
            MARKER,
            DropIntent::Copy,
        )
        .unwrap();
        assert_eq!(read_marker(&object).unwrap().as_deref(), Some(MARKER));
        assert_eq!(read_intent(&object).unwrap(), DropIntent::Copy);
        assert!(offers(&object, 15)); // CF_HDROP offered
    }

    #[test]
    fn marker_only_object_offers_no_file_formats() {
        let _ole = OleApartment::new().unwrap();
        let object = transfer_object(&[], MARKER, DropIntent::Unspecified).unwrap();
        assert_eq!(read_marker(&object).unwrap().as_deref(), Some(MARKER));
        assert_eq!(read_intent(&object).unwrap(), DropIntent::Unspecified);
        assert!(!offers(&object, 15));
        let idlist = register(w!("Shell IDList Array")).unwrap();
        assert!(!offers(&object, idlist));
    }

    #[test]
    fn move_and_link_intents_round_trip_through_the_transfer_object() {
        let _ole = OleApartment::new().unwrap();
        for intent in [DropIntent::Move, DropIntent::Link] {
            let object = transfer_object(&[], MARKER, intent).unwrap();
            assert_eq!(read_intent(&object).unwrap(), intent);
        }
    }

    #[test]
    fn read_intent_rejects_a_short_or_unknown_effect() {
        let _ole = OleApartment::new().unwrap();
        let effect = preferred_drop_effect().unwrap();
        for bytes in [
            &[1u8, 0][..],
            &0u32.to_le_bytes()[..],
            &8u32.to_le_bytes()[..],
        ] {
            let object = transfer_object(&[], MARKER, DropIntent::Unspecified).unwrap();
            set_bytes(&object, effect, bytes).unwrap();
            assert_eq!(
                read_intent(&object).unwrap_err().code,
                FaultCode::InvalidRequest
            );
        }
    }

    #[test]
    fn read_intent_reads_the_effect_as_flags() {
        let _ole = OleApartment::new().unwrap();
        let effect = preferred_drop_effect().unwrap();
        for (value, intent) in [
            (5u32, DropIntent::Copy),
            (3, DropIntent::Copy),
            (7, DropIntent::Copy),
            (6, DropIntent::Move),
            (2, DropIntent::Move),
            (4, DropIntent::Link),
        ] {
            let object = transfer_object(&[], MARKER, DropIntent::Unspecified).unwrap();
            set_bytes(&object, effect, &value.to_le_bytes()).unwrap();
            assert_eq!(read_intent(&object).unwrap(), intent, "effect {value}");
        }
    }

    #[test]
    fn intent_from_effect_rejects_zero_and_unknown_bits() {
        for value in [0u32, 8, 9, 0x8000_0001] {
            assert_eq!(
                intent_from_effect(value).unwrap_err().code,
                FaultCode::InvalidRequest
            );
        }
    }

    #[test]
    fn transfer_object_rejects_an_invalid_marker() {
        let _ole = OleApartment::new().unwrap();
        let fault = transfer_object(&[], "not-a-uuid", DropIntent::Copy).unwrap_err();
        assert_eq!(fault.code, FaultCode::InvalidRequest);
    }

    #[test]
    fn intent_gate_accepts_copy_and_unspecified() {
        assert!(intent_gate(DropIntent::Unspecified, false).is_ok());
        assert!(intent_gate(DropIntent::Copy, false).is_ok());
    }

    #[test]
    fn intent_gate_rejects_move_unless_cut_accepted() {
        assert_eq!(
            intent_gate(DropIntent::Move, false).unwrap_err().code,
            FaultCode::InvalidRequest
        );
        assert!(intent_gate(DropIntent::Move, true).is_ok());
    }

    #[test]
    fn intent_gate_rejects_link_always() {
        assert_eq!(
            intent_gate(DropIntent::Link, true).unwrap_err().code,
            FaultCode::InvalidRequest
        );
    }

    #[test]
    fn zero_sequence_is_access_denied() {
        assert_eq!(
            sequence_or_denied(0).unwrap_err().code,
            FaultCode::AccessDenied
        );
        assert_eq!(sequence_or_denied(7).unwrap(), 7);
    }

    #[test]
    fn publish_rejects_a_malformed_marker_before_touching_the_clipboard() {
        assert_eq!(
            publish_cut_marker("not-a-uuid").unwrap_err().code,
            FaultCode::InvalidRequest
        );
        assert_eq!(
            publish_copy(vec![], "X").unwrap_err().code,
            FaultCode::InvalidRequest
        );
    }

    #[test]
    fn clipboard_state_serializes_in_camel_case() {
        let state = ClipboardState {
            sequence: 5,
            marker: None,
            files: true,
            intent: DropIntent::Move,
        };
        assert_eq!(
            serde_json::to_string(&state).unwrap(),
            r#"{"sequence":5,"marker":null,"files":true,"intent":"move"}"#
        );
    }

    #[test]
    #[ignore = "real clipboard: controller only"]
    fn real_clipboard_copy_round_trip_reports_marker_files_and_copy_intent() {
        // The number can advance after a publish returns, so only its order is checked.
        fn check(label: &str, published: u32, files: bool, intent: DropIntent) {
            let state = read_state().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300));
            let settled = read_state().unwrap();
            println!(
                "{label}: published={published} read={} after_300ms={}",
                state.sequence, settled.sequence
            );
            assert_eq!(state.marker.as_deref(), Some(MARKER));
            assert_eq!(state.files, files);
            assert_eq!(state.intent, intent);
            assert!(state.sequence >= published);
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let published = publish_copy(vec![file.to_string_lossy().into_owned()], MARKER).unwrap();
        check("copy", published, true, DropIntent::Copy);

        let published = publish_cut_marker(MARKER).unwrap();
        check("cut", published, false, DropIntent::Unspecified);
    }

    /// Explorer also makes the list of files only when somebody asks for it, and
    /// needs its messages for that.
    #[test]
    #[ignore = "real clipboard: controller only"]
    fn real_clipboard_files_for_a_server_keep_their_number_once_it_was_told() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let path = file.to_string_lossy().into_owned();
        let (is_put, put) = mpsc::channel();
        let (end, ended) = mpsc::channel::<()>();
        let paths = vec![path.clone()];
        let program = std::thread::spawn(move || {
            let _ole = OleApartment::new().unwrap();
            let object = transfer_object(&paths, MARKER, DropIntent::Copy).unwrap();
            // SAFETY: the data object is alive and owned by this OLE apartment.
            unsafe { OleSetClipboard(&object) }.unwrap();
            is_put.send(()).unwrap();
            while ended.try_recv() == Err(mpsc::TryRecvError::Empty) {
                let mut message = MSG::default();
                // SAFETY: these are the messages of this thread.
                while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                    // SAFETY: as above.
                    unsafe { DispatchMessageW(&message) };
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            // SAFETY: as above; what was promised cannot be made any more.
            unsafe { OleSetClipboard(None) }.unwrap();
        });
        put.recv().unwrap();

        let chosen = current_sequence().unwrap();
        let state = read_chosen_state(chosen).unwrap();
        let after = current_sequence().unwrap();
        let mut taken = Vec::new();
        let visit = |path| {
            taken.push(path);
            Ok(())
        };
        let visited = visit_clipboard_paths(false, Some(state.sequence), visit);
        let at_the_end = current_sequence().unwrap();
        println!(
            "chosen={chosen} told={} after={after} collected={at_the_end}",
            state.sequence
        );
        end.send(()).unwrap();
        program.join().unwrap();

        assert_eq!(state.marker.as_deref(), Some(MARKER));
        assert_eq!((state.files, state.intent), (true, DropIntent::Copy));
        assert_eq!(after, state.sequence);
        visited.unwrap();
        assert_eq!(taken, [path]);
        assert_eq!(at_the_end, state.sequence);
        // They are gone by now.
        let changed = read_chosen_state(state.sequence).unwrap_err();
        assert_eq!(changed.code, FaultCode::StaleRequest);
    }

    #[test]
    fn valid_marker_accepts_only_lowercase_uuids() {
        assert!(valid_marker(MARKER));
        assert!(!valid_marker("0F8FAD5B-D9CB-469F-A165-70867728950E"));
        assert!(!valid_marker("0f8fad5b"));
        assert!(!valid_marker(""));
    }

    #[test]
    #[ignore = "real clipboard: controller only"]
    fn real_clipboard_flushed_sequence_is_stable_and_marker_survives_flush() {
        let _ole = OleApartment::new().unwrap();
        let object = transfer_object(&[], MARKER, DropIntent::Unspecified).unwrap();
        // SAFETY: the data object is alive and owned by this OLE apartment.
        unsafe { OleSetClipboard(&object) }.unwrap();
        // SAFETY: reading the sequence number has no preconditions.
        let s1 = unsafe { GetClipboardSequenceNumber() };
        // SAFETY: this thread set the clipboard object inside the live apartment.
        unsafe { OleFlushClipboard() }.unwrap();
        // SAFETY: reading the sequence number has no preconditions.
        let s2 = unsafe { GetClipboardSequenceNumber() };
        std::thread::sleep(std::time::Duration::from_millis(300));
        // SAFETY: reading the sequence number has no preconditions.
        let s3 = unsafe { GetClipboardSequenceNumber() };
        // SAFETY: OLE is initialized on this thread.
        let current = unsafe { OleGetClipboard() }.unwrap();
        let marker = read_marker(&current).unwrap();
        println!("s1={s1} s2={s2} s3={s3}");
        assert_eq!(s3, s2);
        assert_eq!(marker.as_deref(), Some(MARKER));
    }
}
