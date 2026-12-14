use anyhow::{bail, Context, Result};
use calb::{apply, load_declaration, Options};
use clap::{Parser, Subcommand};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "calb",
    about = "Make a calrs booking page hold exactly a declaration"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Write the declaration into the calrs database (one immediate transaction; run while calrs is idle)
    Apply(Args),
    /// List the drift between the declaration and the database; change nothing (exit 3 when there is drift)
    Check(Args),
}

#[derive(clap::Args)]
struct Args {
    /// The calrs SQLite file (calrs.db in its data directory)
    #[arg(long)]
    db: PathBuf,
    /// The declaration as JSON (nix eval --json of the private values file)
    #[arg(long)]
    declaration: PathBuf,
    /// Fill @NAME@ from the first line of a file: NAME=PATH (a value that is secret never goes into argv)
    #[arg(long = "set-file", value_name = "NAME=PATH")]
    set_file: Vec<String>,
    /// Leave unfilled placeholders as written (a dry look only; refused by apply)
    #[arg(long)]
    allow_unset: bool,
    /// Also remove undeclared booking questions inside declared types
    #[arg(long)]
    prune: bool,
}

fn values(a: &Args) -> Result<BTreeMap<String, String>> {
    let mut m = BTreeMap::new();
    for (k, v) in std::env::vars() {
        if let Some(n) = k.strip_prefix("CALB_") {
            if !n.is_empty()
                && n.chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            {
                m.insert(n.to_string(), v);
            }
        }
    }
    for s in &a.set_file {
        let (n, p) = s.split_once('=').context("--set-file wants NAME=PATH")?;
        let text =
            std::fs::read_to_string(p).with_context(|| format!("reading the value of {n}"))?;
        m.insert(n.to_string(), text.lines().next().unwrap_or("").to_string());
    }
    Ok(m)
}

fn run(cmd: Cmd) -> Result<bool> {
    let (a, check) = match cmd {
        Cmd::Apply(a) => (a, false),
        Cmd::Check(a) => (a, true),
    };
    if a.allow_unset && !check {
        bail!("--allow-unset is only for check: apply never writes a placeholder");
    }
    let json = std::fs::read_to_string(&a.declaration).context("reading the declaration")?;
    let d = load_declaration(&json, &values(&a)?, a.allow_unset)?;
    let mut conn =
        rusqlite::Connection::open_with_flags(&a.db, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .context("opening the calrs database (it must exist: start calrs once)")?;
    conn.busy_timeout(std::time::Duration::from_secs(30))?;
    let rep = apply(
        &mut conn,
        &d,
        Options {
            check,
            prune: a.prune,
        },
    )?;
    for c in &rep.changes {
        println!("{} {c}", if check { "drift:" } else { "changed:" });
    }
    for n in &rep.notices {
        println!("notice: {n}");
    }
    if rep.changes.is_empty() {
        println!("no change: the database holds the declaration");
    }
    Ok(!rep.changes.is_empty())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let is_check = matches!(cli.cmd, Cmd::Check(_));
    match run(cli.cmd) {
        Ok(drift) if drift && is_check => ExitCode::from(3),
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("calb: {e:#}");
            ExitCode::from(1)
        }
    }
}
