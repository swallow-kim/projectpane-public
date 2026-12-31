//! Puts files from servers on this PC. A file gets its name when it is whole,
//! and it never takes the place of another one.
use super::{
    files::{End, Flow, on_disk},
    replace::part_name,
    source::{Source, note},
};
use crate::domain::{Fault, FaultCode};
use std::{
    fs::{self, File, FileTimes},
    io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};
use tokio::{join, task::spawn_blocking};
use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

/// Puts the content of `source` at `target`, where nothing may be. Tells what is
/// amiss with the file that is there after that.
pub(super) async fn fetch(
    flow: &Arc<Flow>,
    source: &Source,
    target: PathBuf,
) -> Result<Option<FaultCode>, Fault> {
    let path = target.with_file_name(part_name()?);
    let make = {
        let path = path.clone();
        spawn_blocking(move || File::create_new(path))
    };
    let (content, file) = join!(source.open(flow, None), make);
    let file = file.map_err(|_| Fault::new(FaultCode::IoError))??;
    let part = Part {
        path,
        is_there: true,
    };
    let to = End::pc(file);
    let fill = async {
        let mut content = content?;
        flow.copy_all(&mut content, &to, false).await?;
        Ok((content.has_grown().await?, content.modified()))
    };
    let filled: Result<_, Fault> = fill.await;
    let End::Pc(file) = &to else {
        return Err(Fault::new(FaultCode::IoError));
    };
    // It waits for what is still being written. When something has gone wrong
    // the file is removed there too.
    let stop = flow.stop().clone();
    let finish = move |file: &File| {
        let (has_grown, modified) = filled?;
        let has_time = modified.is_some_and(|modified| {
            let times = FileTimes::new().set_modified(modified);
            file.set_times(times).is_ok()
        });
        stop.check()?;
        part.rename(&target)?;
        Ok(note(has_grown, has_time))
    };
    on_disk(file, finish).await
}

/// A file with another name until it is whole. It is removed with this.
struct Part {
    path: PathBuf,
    is_there: bool,
}

impl Part {
    fn rename(mut self, target: &Path) -> Result<(), Fault> {
        rename_new(&self.path, target)?;
        self.is_there = false;
        Ok(())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if self.is_there {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Gives a file a name that no other has.
// Win32 contract: https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-movefileexw
fn rename_new(from: &Path, to: &Path) -> Result<(), Fault> {
    let wide = |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain([0]).collect() };
    let (from, to) = (wide(from), wide(to));
    let mut attempt = 0;
    loop {
        // SAFETY: FFI category 8: both buffers are initialized, NUL-terminated
        // UTF-16 and live immutably throughout this synchronous call. Without a
        // flag nothing is replaced.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        attempt += 1;
        match error.raw_os_error() {
            // ERROR_FILE_EXISTS and ERROR_ALREADY_EXISTS.
            Some(80 | 183) => return Err(Fault::new(FaultCode::DestinationExists)),
            // A virus scanner can have it open for a moment.
            Some(5 | 32 | 33) if attempt < 4 => {
                thread::sleep(Duration::from_millis(15 * attempt));
            }
            _ => return Err(error.into()),
        }
    }
}
