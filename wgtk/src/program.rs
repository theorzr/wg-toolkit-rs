//! What the programs running the apps share: their sockets, their logs, the script model and the keys they read, and how
//! they end. It is internal to the crates of this workspace, only there with the `__program` feature, and may change at any
//! time.

use std::net::{SocketAddr, SocketAddrV4};
use std::process::ExitCode;
use std::sync::Mutex;
use std::path::Path;
use std::{fmt, fs};
use std::fs::File;

use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::fmt::format::{Format, Writer};
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::{EnvFilter, Layer};
use tracing::level_filters::LevelFilter;
use rsa::{RsaPrivateKey, RsaPublicKey};
use tracing::{Event, Subscriber};

use crate::util::socket::RangeSocketAddr;
use crate::net::socket::PacketSocket;
use crate::res::fs::ResFilesystem;
use crate::script::{self, Script};


/// The environment variable filtering what the programs log to the console, written as that of `tracing_subscriber`:
/// `debug`, or `info,wgtk::net=trace`. Our choice.
const LOG_VAR: &str = "WGTK_LOG";


/// What a program's steps return: why it has to stop, as its user is told, if they fail.
pub type ProgramResult<T> = Result<T, String>;


/// How a program ends, its user being told why if it failed.
pub fn exit(result: ProgramResult<()>) -> ExitCode {
    if let Err(message) = result {
        eprintln!("{message}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Bind the socket of an app on a free port of this range.
pub fn bind_app(range: RangeSocketAddr) -> ProgramResult<PacketSocket> {
    PacketSocket::bind(range).map_err(|e| format!("Failed to bind the app at {range}: {e}"))
}

/// Where the socket of an app is bound, on IPv4 as its clients are told addresses.
pub fn app_addr(socket: &PacketSocket) -> ProgramResult<SocketAddrV4> {
    match socket.addr() {
        Ok(SocketAddr::V4(addr)) => Ok(addr),
        Ok(SocketAddr::V6(addr)) => Err(format!("Expected an app bound on IPv4, got {addr}")),
        Err(e) => Err(format!("Failed to read the address of the app: {e}")),
    }
}

/// Load the script model of the game installed in this directory: its entities, interfaces and aliases.
pub fn load_script(game_dir: &Path) -> ProgramResult<Script> {

    let fs = ResFilesystem::new(game_dir.join("res"))
        .map_err(|e| format!("Failed to open resource filesystem, reason: {e}"))?;

    script::load(&fs)
        .map_err(|e| format!("Failed to load script model, reason: {e}"))

}

/// Read the private key in this PEM file, which an app decrypts its clients' logins with.
pub fn read_private_key(path: &Path) -> ProgramResult<RsaPrivateKey> {
    let content = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read private key at {}: {e}", path.display()))?;
    RsaPrivateKey::from_pkcs8_pem(&content)
        .map_err(|e| format!("Failed to decode PKCS#8 private key: {e}"))
}

/// Read the public key in this PEM file, which logins are encrypted for an app with.
pub fn read_public_key(path: &Path) -> ProgramResult<RsaPublicKey> {
    let content = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read public key at {}: {e}", path.display()))?;
    RsaPublicKey::from_public_key_pem(&content)
        .map_err(|e| format!("Failed to decode PEM public key: {e}"))
}

/// Log to the console, each line after the app's name if any, its port say, and to this
/// trace file.
///
/// The console gets the usual human-readable log, filtered as [`log_filter`] says. The trace file always gets DEBUG-and-up as JSON Lines, one line per event with its
/// structured fields (element id, request id, decoded/raw content, ...), so that the message
/// exchanges of a full session (login, hangar, a battle, ...) can be followed afterwards. TRACE
/// is left out of it: it's internal packet/channel transport bookkeeping (sequence numbers, acks,
/// fragment reassembly, ...), which would drown out the element-level events.
pub fn init_tracing(trace_path: &str, name: Option<&str>) -> ProgramResult<()> {

    let trace_file = File::create(trace_path)
        .map_err(|e| format!("Failed to create trace file at {trace_path}: {e}"))?;

    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer()
            .event_format(AppLogFormat {
                name: name.map(str::to_string),
                format: Format::default(),
            })
            .with_filter(log_filter()))
        .with(tracing_subscriber::fmt::layer()
            .json()
            .with_writer(Mutex::new(trace_file))
            .with_filter(LevelFilter::DEBUG))
        .init();

    Ok(())

}

/// What a program logs to the console, as the `WGTK_LOG` environment variable says, INFO and up without it.
pub fn log_filter() -> EnvFilter {
    EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .with_env_var(LOG_VAR)
        .from_env_lossy()
}


/// The console's log format: each line after its app's name, if any, then as tracing's
/// default format writes it, so that the lines of the apps of one terminal tell apart.
struct AppLogFormat {
    /// The app's name, its port say.
    name: Option<String>,
    /// How the rest of the line is written.
    format: Format,
}

impl<S, N> FormatEvent<S, N> for AppLogFormat
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(&self, ctx: &FmtContext<'_, S, N>, mut writer: Writer<'_>, event: &Event<'_>) -> fmt::Result {
        if let Some(name) = &self.name {
            write!(writer, "[{name}] ")?;
        }
        self.format.format_event(ctx, writer, event)
    }
}
