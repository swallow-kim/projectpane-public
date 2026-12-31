//! Clipboard transfer objects carrying a ProjectPane marker format.

use super::{
    OleApartment, ShellSelection, current_clipboard_object, format, get_clipboard_object,
    native_error, same_clipboard_sequence, set_and_flush_clipboard,
};
use crate::domain::{Fault, FaultCode};
use serde::Serialize;
use std::cell::Cell;
use windows::{
    Win32::{
        Foundation::{DV_E_CLIPFORMAT, DV_E_FORMATETC, DV_E_TYMED, S_OK},
        System::{
            Com::{IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL},
            DataExchange::{GetClipboardSequenceNumber, RegisterClipboardFormatW},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{OleFlushClipboard, OleSetClipboard, ReleaseStgMedium},
        },
        UI::Shell::SHCreateDataObject,
    },
    core::{HRESULT, PCWSTR, w},
};

pub const MARKER_FORMAT: PCWSTR = w!("ProjectPane.Transfer");
const CF_HDROP: u16 = 15;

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

// Reads the marker, the effect and whether files are offered. The file list is
// asked for, but not looked at.
pub fn read_state() -> Result<ClipboardState, Fault> {
    let _ole = OleApartment::new()?;
    let read = || {
        let object = get_clipboard_object()?;
        let files = offers(&object, CF_HDROP);
        if files {
            have_made(&object, CF_HDROP);
        }
        Ok((read_marker(&object)?, files, read_intent(&object)?))
    };
    let (sequence, (marker, files, intent)) = read_settled(current_sequence, read)?;
    Ok(ClipboardState {
        sequence,
        marker,
        files,
        intent,
    })
}

/// What `read` finds on the clipboard, with the number that belongs to it. Some
/// programs only make their data when somebody asks for it, and the number
/// changes by that. So it is read again until the number stays.
fn read_settled<T>(
    current: impl Fn() -> Result<u32, Fault>,
    mut read: impl FnMut() -> Result<T, Fault>,
) -> Result<(u32, T), Fault> {
    let mut before = current()?;
    for _ in 0..4 {
        let found = read()?;
        let after = current()?;
        if after == before {
            return Ok((after, found));
        }
        before = after;
    }
    Err(Fault::new(FaultCode::Busy))
}

/// Has the program make its data now, if it has not done so yet. Whether that
/// works is seen when somebody needs it.
fn have_made(object: &IDataObject, format_id: u16) {
    // SAFETY: the object is alive and the FORMATETC is fully initialized.
    if let Ok(mut medium) = unsafe { object.GetData(&format(format_id)) } {
        // SAFETY: the medium was returned by GetData and is released exactly once.
        unsafe { ReleaseStgMedium(&mut medium) };
    }
}

// Shell data objects answer S_FALSE for formats they lack, so only S_OK means offered.
pub(crate) fn offers(object: &IDataObject, format_id: u16) -> bool {
    // SAFETY: the object is alive and the FORMATETC is fully initialized.
    let result = unsafe { object.QueryGetData(&format(format_id)) };
    result == S_OK
}

pub(crate) fn read_marker(object: &IDataObject) -> Result<Option<String>, Fault> {
    // A valid marker is 36 bytes plus NUL; anything longer is not ours.
    let Some(bytes) = get_bytes(object, register(MARKER_FORMAT)?, 64, false)? else {
        return Ok(None);
    };
    let text = bytes.split(|byte| *byte == 0).next().unwrap_or_default();
    Ok(std::str::from_utf8(text)
        .ok()
        .filter(|marker| valid_marker(marker))
        .map(str::to_owned))
}

pub(crate) fn read_intent(object: &IDataObject) -> Result<DropIntent, Fault> {
    let Some(bytes) = get_bytes(object, preferred_drop_effect()?, 4, true)? else {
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
    use crate::platform::explorer::OleApartment;
    use windows::Win32::{
        Foundation::{E_NOTIMPL, OLE_E_ADVISENOTSUPPORTED},
        System::{
            Com::{
                FORMATETC, IAdviseSink, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, TYMED_NULL,
            },
            Ole::OleGetClipboard,
        },
    };
    use windows::core::{BOOL, Ref, implement};

    const MARKER: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

    // Offers CF_HDROP for one real file and answers the drop-effect format with a
    // chosen failure or an empty (TYMED_NULL) medium; other formats are absent.
    #[implement(IDataObject)]
    struct EffectSource {
        effect: Option<HRESULT>,
        drop: Vec<u8>,
    }

    impl IDataObject_Impl for EffectSource_Impl {
        fn GetData(&self, format: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
            // SAFETY: COM passes a valid FORMATETC for the duration of the call.
            let id = unsafe { (*format).cfFormat };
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
        fn QueryGetData(&self, _: *const FORMATETC) -> HRESULT {
            E_NOTIMPL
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
        (EffectSource { effect, drop }.into(), dir)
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

    /// Some programs only make their data when somebody asks for it, and the number
    /// changes by that.
    #[test]
    fn the_state_has_the_number_that_stays_after_it_was_read() {
        let number = Cell::new(7);
        let reads = Cell::new(0);
        let read = |changes: u32| {
            reads.set(reads.get() + 1);
            if reads.get() <= changes {
                number.set(number.get() + 1);
            }
            Ok(reads.get())
        };
        let current = || Ok(number.get());

        assert_eq!(read_settled(current, || read(0)).unwrap(), (7, 1));
        reads.set(0);
        assert_eq!(read_settled(current, || read(1)).unwrap(), (8, 2));
        reads.set(0);
        let never = read_settled(current, || read(u32::MAX));
        assert_eq!(never.unwrap_err().code, FaultCode::Busy);
        assert!(reads.get() < 10);
    }

    #[test]
    fn a_missing_effect_is_unspecified() {
        let object: IDataObject = EffectSource {
            effect: Some(DV_E_FORMATETC),
            drop: Vec::new(),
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
