mod discovery;
mod engine;
mod guard;
mod language;
mod workers;

use clap::Parser;
use similar::TextDiff;
use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::ExitCode,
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
    let start = args.path.as_deref().unwrap_or(Path::new("."));
    let discovery::Discovery {
        root,
        files,
        excluded,
        warnings,
    } = discovery::discover(start, args.path.is_some())?;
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
    let process = |file: &Path| {
        let label = file.strip_prefix(&root).unwrap_or(file);
        let mut report = Report::default();
        if let Err(e) = process_file(&args, &guarded_root, file, label, &mut report) {
            report.error = Some(e.to_string());
        }
        report
    };
    let emit = |file: &Path, report: Report| {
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
    let jobs = if args.list_files {
        Some(NonZeroUsize::MIN)
    } else {
        args.jobs
    };
    workers::run(&files, jobs, process, emit)?;
    if !args.list_files {
        let action = if args.diff || args.check {
            "would change"
        } else {
            "changed"
        };
        eprintln!("{action}: {changed}");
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
