//! Puts files from servers on this PC. A file gets its name when it is whole,
//! and it never takes the place of another one.
use super::{
    files::{End, Flow, on_disk},
    replace::part_name,
    source::{Source, note},
};
use crate::{
    domain::{Fault, FaultCode},
    platform::file_operations::PlannedPath,
};
use std::{
    fs::{File, FileTimes},
    sync::Arc,
};
use tokio::{join, task::spawn_blocking};

/// Puts the content of `source` at `target`, where nothing may be. Tells what is
/// amiss with the file that is there after that.
pub(super) async fn fetch(
    flow: &Arc<Flow>,
    source: &Source,
    target: PlannedPath,
) -> Result<Option<FaultCode>, Fault> {
    let part = part_name()?;
    let begin = spawn_blocking(move || {
        let part = target.begin(&part)?;
        Ok((part.file()?, part))
    });
    let (content, begun) = join!(source.open(flow, None), begin);
    let begun: Result<_, Fault> = begun.map_err(|_| Fault::new(FaultCode::IoError))?;
    let (file, part) = begun?;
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
        let part = part;
        let (has_grown, modified) = filled?;
        let has_time = modified.is_some_and(|modified| {
            let times = FileTimes::new().set_modified(modified);
            file.set_times(times).is_ok()
        });
        stop.check()?;
        part.end()?;
        Ok(note(has_grown, has_time))
    };
    on_disk(file, finish).await
}
