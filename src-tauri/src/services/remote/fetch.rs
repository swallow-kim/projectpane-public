//! Puts files from servers on this PC. A file gets its name when it is whole,
//! and it never takes the place of another one.
use super::{
    files::{End, Flow, on_disk},
    replace::part_name,
    source::{Source, note},
};
use crate::{
    domain::{Fault, FaultCode},
    platform::file_operations::{NewFile, PlannedPath},
};
use std::{
    fs::{File, FileTimes},
    path::Path,
    sync::Arc,
};
use tokio::{join, task::spawn_blocking};

/// Puts the content of `source` at `target`, where nothing may be. It is called
/// `shown` for people. Tells what is amiss with the file that is there after
/// that.
pub(super) async fn fetch(
    flow: &Arc<Flow>,
    source: &Source,
    target: PlannedPath,
    shown: &Path,
) -> Result<Option<FaultCode>, Fault> {
    let name = part_name()?;
    let shown = shown.with_file_name(&name);
    let stop = flow.stop().clone();
    let begin = spawn_blocking(move || {
        // It can have waited for a thread.
        stop.check()?;
        let part = target.begin(&name)?;
        Ok((part.file()?, part))
    });
    let (content, begun) = join!(source.open(flow, None), begin);
    let begun: Result<_, Fault> = begun.map_err(|_| Fault::new(FaultCode::IoError))?;
    let (file, part) = begun?;
    let to = End::pc(file);
    let fill = async {
        let mut content = content?;
        // The list of a folder does not always tell it.
        if content.size().is_some_and(|size| size > flow.most) {
            return Err(Fault::new(FaultCode::TooLargeToEdit));
        }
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
        let mut part = part;
        let end = |part: &mut NewFile| {
            let (has_grown, modified) = filled?;
            let has_time = modified.is_some_and(|modified| {
                let times = FileTimes::new().set_modified(modified);
                file.set_times(times).is_ok()
            });
            part.end(|| stop.check())?;
            Ok(note(has_grown, has_time))
        };
        let ended: Result<_, Fault> = end(&mut part);
        let is_left = ended.is_err() && part.remove().is_err();
        Ok((ended, is_left))
    };
    let (ended, is_left) = on_disk(file, finish).await?;
    if is_left {
        flow.left_here().push(shown);
    }
    ended
}

#[cfg(test)]
mod tests {
    use super::{
        super::{budget::Budgets, turns::Stop},
        *,
    };
    use std::{fs, iter::empty, sync::mpsc};
    use tokio::{runtime::Builder, sync::watch};

    /// All threads for files can be busy for a long time.
    #[test]
    fn nothing_begins_on_this_pc_after_a_cancel() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("a.txt"), "x").unwrap();
        let down = folder.path().join("down");
        fs::create_dir(&down).unwrap();
        let (source, _) = PlannedPath::chosen(&folder.path().join("a.txt")).unwrap();
        let target = PlannedPath::folder(&down).unwrap().inside("a.txt");
        let mut runtime = Builder::new_current_thread();
        let runtime = runtime.max_blocking_threads(1).build().unwrap();
        let (cancel, stopped) = watch::channel(false);
        let (go_on, wait) = mpsc::channel::<()>();

        let fetched = runtime.block_on(async {
            spawn_blocking(move || wait.recv());
            let flow = Flow::new(Budgets::of(empty()), Stop::when(stopped));
            let (flow, source) = (Arc::new(flow), Source::Pc(source));
            let cancel = async {
                // Whoever looks for the folder after that has begun.
                fs::remove_dir(&down).unwrap();
                cancel.send_replace(true);
                drop(go_on);
            };
            let fetch = fetch(&flow, &source, target.unwrap(), &down);
            join!(fetch, cancel).0
        });

        assert_eq!(fetched, Err(Fault::new(FaultCode::Cancelled)));
    }
}
