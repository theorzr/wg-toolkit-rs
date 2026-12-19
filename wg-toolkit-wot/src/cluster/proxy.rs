//! The proxy of the real server: a login proxy and a base proxy, see the `cluster`
//! module.

use std::ffi::OsString;
use std::path::Path;

use crate::{CliResult, ProxyArgs};


pub fn run(args: ProxyArgs, game_dir: &Path) -> CliResult<()> {

    let real_login_app = OsString::from(args.real_login_app.to_string());

    let mut login_args = super::login_args(args.apps.bind_login_app, &args.login);
    login_args.extend([OsString::from("--real-login-app"), real_login_app.clone()]);
    if let Some(real_pub_key_path) = &args.real.real_pub_key_path {
        login_args.extend([OsString::from("--real-pub-key-path"), real_pub_key_path.into()]);
    }

    let bind_base_app = args.apps.bind_base_app;
    super::run(
        game_dir,
        &args.apps.bind_login_app.port().to_string(),
        login_args,
        &bind_base_app.port().to_string(),
        |login_link| {
            ["app", "proxy", "--bind"]
                .map(OsString::from)
                .into_iter()
                .chain([
                    OsString::from(bind_base_app.to_string()),
                    OsString::from("--login-link"),
                    OsString::from(login_link.to_string()),
                    OsString::from("--real-login-app"),
                    real_login_app,
                ])
                .chain(args.capture.capture.into_iter().flat_map(|capture| {
                    [OsString::from("--capture"), capture.into_os_string()]
                }))
                .collect()
        },
    )

}
