//! The server: a login app and a base app, see the `cluster` module.

use std::ffi::OsString;
use std::path::Path;

use crate::{CliResult, ServerArgs};


pub fn run(args: ServerArgs, game_dir: &Path) -> CliResult<()> {

    let mut login_args = super::login_args(args.apps.bind_login_app, &args.login);
    login_args.extend([OsString::from("--name"), OsString::from(&args.name)]);

    let bind_base_app = args.apps.bind_base_app;
    super::run(
        game_dir,
        &args.apps.bind_login_app.port().to_string(),
        login_args,
        &bind_base_app.port().to_string(),
        |login_link| {
            ["app", "base", "--bind"]
                .map(OsString::from)
                .into_iter()
                .chain([
                    OsString::from(bind_base_app.to_string()),
                    OsString::from("--login-link"),
                    OsString::from(login_link.to_string()),
                ])
                .chain(args.base_args)
                .collect()
        },
    )

}
