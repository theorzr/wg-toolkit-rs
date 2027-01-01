//! The window showing the database that the apps of a cluster share, whatever their game, see [`window`].

mod window;

use std::process::ExitCode;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use wgtk::program::{self, ProgramResult};
use wgtk::app::db::SqliteDatabase;


/// Look at the database that the apps of a cluster share.
///
/// A window shows its base apps, their loads and entities, and its accounts, whose names, emails,
/// permissions and passwords can be changed.
#[derive(Debug, Parser)]
#[command(version, author, disable_help_subcommand = true, max_term_width = 100)]
struct Cli {
    /// The kind of database.
    #[command(subcommand)]
    cmd: Command,
}

/// The kinds of databases.
#[derive(Debug, Subcommand)]
enum Command {
    /// A database in an SQLite file.
    Sqlite(SqliteArgs),
}

/// The arguments of `sqlite`.
#[derive(Debug, Args)]
struct SqliteArgs {
    /// The database's file, made already by an app of the cluster.
    #[arg(env = "WGTK_DB")]
    file: PathBuf,
}


fn main() -> ExitCode {

    let result = match Cli::parse().cmd {
        Command::Sqlite(args) => show_sqlite(args),
    };

    program::exit(result)

}

/// Show a database in an SQLite file.
fn show_sqlite(args: SqliteArgs) -> ProgramResult<()> {
    let database = SqliteDatabase::open_existing(&args.file)
        .map_err(|e| format!("Failed to open the database {}: {e}", args.file.display()))?;
    window::show(&args.file, Box::new(database))
}
