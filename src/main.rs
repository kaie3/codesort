mod discovery;
mod engine;
mod guard;

use clap::Parser;
use similar::TextDiff;
use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::mpsc,
    thread,
};

#[derive(Parser)]
#[command(version, about, group(clap::ArgGroup::new("mode").args(["diff","check","list_files"])))]
struct Args {
    /// Explicit project directory or a single source file
    path: Option<PathBuf>,
    /// Print a unified diff, without writing
    #[arg(long)]
    diff: bool,
    /// Exit 1 if the project would change; do not write
    #[arg(long)]
    check: bool,
    /// Print the selected source paths; do not write
    #[arg(long)]
    list_files: bool,
    /// Permit sorting supported literal sequences; may change behavior
    #[arg(long)]
    sequences: bool,
    /// Maximum concurrent files (default: available CPUs, up to 4)
    #[arg(short = 'j', long)]
    jobs: Option<NonZeroUsize>,
}

#[derive(Default)]
struct Report {
    warnings: Vec<String>,
    stdout: String,
    changed: bool,
    error: Option<String>,
}

fn process_file(
    args: &Args,
    root: &guard::Root,
    file: &Path,
    label: &Path,
    report: &mut Report,
) -> Result<(), Box<dyn std::error::Error>> {
    let guarded = root.source(file)?;
    if args.list_files {
        report.stdout = format!("{}\n", label.display());
        return Ok(());
    }
    let source = guarded.read()?;
    let (output, warnings) = engine::transform(file, &source, args.sequences)?;
    report.warnings = warnings;
    if output == source {
        return Ok(());
    }
    if args.diff {
        let label = label.display();
        report.stdout = TextDiff::from_lines(&source, &output)
            .unified_diff()
            .header(&format!("a/{label}"), &format!("b/{label}"))
            .to_string();
    } else if !args.check {
        guarded.replace(source.as_bytes(), output.as_bytes())?;
    }
    report.changed = true;
    Ok(())
}

fn run(args: Args) -> Result<u8, Box<dyn std::error::Error>> {
    let explicit = args.path.is_some();
    let start = args.path.clone().unwrap_or(std::env::current_dir()?);
    let discovery::Discovery {
        root,
        files,
        excluded,
        warnings,
    } = discovery::discover(&start, explicit)?;
    let guarded_root = guard::Root::open(&root)?;
    for w in warnings {
        eprintln!("warning: {w}");
    }
    eprintln!(
        "project: {} | selected: {} | excluded: {excluded}",
        root.display(),
        files.len()
    );
    let mut errors = false;
    let mut changed = 0usize;
    let process = |file: &PathBuf| {
        let label = file.strip_prefix(&root).unwrap_or(file);
        let mut report = Report::default();
        if let Err(e) = process_file(&args, &guarded_root, file, label, &mut report) {
            report.error = Some(e.to_string());
        }
        report
    };
    let mut emit = |file: &PathBuf, report: Report| {
        let label = file.strip_prefix(&root).unwrap_or(file).display();
        for w in report.warnings {
            eprintln!("warning: {label}: {w}");
        }
        if !report.stdout.is_empty() {
            print!("{}", report.stdout);
        }
        changed += usize::from(report.changed);
        if let Some(e) = report.error {
            errors = true;
            eprintln!("error: {label}: {e}");
        }
    };
    let jobs = args
        .jobs
        .map(NonZeroUsize::get)
        .unwrap_or_else(|| {
            thread::available_parallelism()
                .map_or(1, NonZeroUsize::get)
                .min(4)
        })
        .min(files.len());
    if jobs <= 1 || args.list_files {
        for file in &files {
            emit(file, process(file));
        }
    } else {
        thread::scope(|scope| -> std::io::Result<()> {
            // Round-robin assignment keeps output ordered with at most one pending report per worker.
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
        })?;
    }
    if !args.list_files {
        eprintln!(
            "{}: {changed}",
            if args.diff || args.check {
                "would change"
            } else {
                "changed"
            }
        );
    }
    Ok(if errors {
        2
    } else if args.check && changed > 0 {
        1
    } else {
        0
    })
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}
