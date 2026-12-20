use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

/// Process files concurrently while reporting results in discovery order.
pub fn run<R: Send>(
    files: &[PathBuf],
    jobs: Option<NonZeroUsize>,
    process: impl Fn(&Path) -> R + Sync,
    mut emit: impl FnMut(&Path, R),
) -> std::io::Result<()> {
    let jobs = jobs
        .map(NonZeroUsize::get)
        .unwrap_or_else(|| {
            thread::available_parallelism()
                .map_or(1, NonZeroUsize::get)
                .min(4)
        })
        .min(files.len());
    if jobs <= 1 {
        for file in files {
            emit(file, process(file));
        }
        return Ok(());
    }
    thread::scope(|scope| {
        // Round-robin assignment keeps output ordered with at most one pending report per worker.
        let process = &process;
        let mut receivers = Vec::with_capacity(jobs);
        for offset in 0..jobs {
            let (tx, rx) = mpsc::sync_channel(0);
            receivers.push(rx);
            let assigned = files.iter().skip(offset).step_by(jobs);
            thread::Builder::new()
                .stack_size(8 * 1024 * 1024)
                .spawn_scoped(scope, move || {
                    for file in assigned {
                        if tx.send(process(file)).is_err() {
                            break;
                        }
                    }
                })?;
        }
        for (i, file) in files.iter().enumerate() {
            let report = receivers[i % jobs].recv().map_err(std::io::Error::other)?;
            emit(file, report);
        }
        Ok(())
    })
}
