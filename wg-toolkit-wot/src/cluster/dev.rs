//! The development server: a login app and the development manager of its base apps,
//! see the `cluster` and `dev` modules.

use std::ffi::OsString;
use std::path::Path;

use crate::{CliResult, DevArgs};


pub fn run(args: DevArgs, game_dir: &Path) -> CliResult<()> {

    let mut login_args = super::login_args(args.bind_login_app, &args.login);
    login_args.extend([OsString::from("--name"), OsString::from(&args.name)]);

    let bind_base_app = args.bind_base_app;
    super::run(
        game_dir,
        &args.bind_login_app.port().to_string(),
        login_args,
        "dev",
        |login_link| {
            ["app", "dev", "--bind"]
                .map(OsString::from)
                .into_iter()
                .chain([
                    OsString::from(bind_base_app.to_string()),
                    OsString::from("--login-link"),
                    OsString::from(login_link.to_string()),
                    OsString::from("--"),
                ])
                .chain(args.base_args)
                .collect()
        },
    )

}
