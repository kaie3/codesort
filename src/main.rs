mod discovery;
mod engine;
mod guard;

use clap::Parser;
use similar::TextDiff;
use std::{path::PathBuf, process::ExitCode};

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
}

fn run(args: Args) -> Result<u8, Box<dyn std::error::Error>> {
    let explicit = args.path.is_some();
    let start = args.path.unwrap_or(std::env::current_dir()?);
    let (root, files, excluded, warnings) = discovery::discover(&start, explicit)?;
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
    for file in files {
        let label = file.strip_prefix(&root).unwrap_or(&file).display();
        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            let guarded = guarded_root.source(&file)?;
            if args.list_files {
                println!("{label}");
                return Ok(());
            }
            let source = guarded.read()?;
            let (output, warnings) = engine::transform(&file, &source, args.sequences)?;
            for w in warnings {
                eprintln!("warning: {label}: {w}");
            }
            if output == source {
                return Ok(());
            }
            if args.diff {
                let label_a = format!("a/{label}");
                let label_b = format!("b/{label}");
                print!(
                    "{}",
                    TextDiff::from_lines(&source, &output)
                        .unified_diff()
                        .header(&label_a, &label_b)
                );
            } else if !args.check {
                guarded.replace(source.as_bytes(), output.as_bytes())?;
            }
            changed += 1;
            Ok(())
        })();
        if let Err(e) = result {
            errors = true;
            eprintln!("error: {label}: {e}");
        }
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
