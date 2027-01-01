//! The commands a client sends to its account, and what answers them: the codes this server
//! handles, under the names of the game's `AccountCommands.pyc`, and of its `constants.pyc` for the
//! tokens.
//!
//! * The client calls one of the base methods named `doCmd*`. Every variant starts with a
//!   request id and a command code ([`CMD_SYNC_DATA`], ...), followed by the command's
//!   own arguments.
//! * The server answers with the client method `onCmdResponse`, given the request id, a result
//!   and an error text, or `onCmdResponseExt` with a pickled dict as a fourth argument. The
//!   result is one of the `RES_*` codes.
//! * A result of [`RES_STREAM`] means the payload follows as a resource stream whose id is
//!   the request id: a `ResourceHeader`, then `ResourceFragment`s, holding a
//!   zlib-compressed pickle.
//!
//! Request ids from 220 up are allocated by the client per call. Those below are predefined:
//! [`REQUEST_ID_NO_RESPONSE`] marks a command that is never answered, and others name streams the
//! server sends without a response.
//!
//! Tokens follow the same request/answer pattern through `requestToken` and `onTokenReceived`, with
//! their own request ids and types, [`TOKEN_TYPE_XMPPCS`] say.


/// The command failed.
pub const RES_FAILURE: i16 = -1;
/// The command succeeded.
pub const RES_SUCCESS: i16 = 0;
/// The command succeeded, its answer following as a resource stream.
pub const RES_STREAM: i16 = 1;
/// The command succeeded, its answer being what the client has already.
pub const RES_CACHE: i16 = 2;

/// The request id of a command that is never answered.
pub const REQUEST_ID_NO_RESPONSE: i16 = 202;

/// The type of the token that the client logs in to its chat server with.
pub const TOKEN_TYPE_XMPPCS: u8 = 1;


/// Define each code as a constant, plus a function naming a code by its constant.
macro_rules! named_codes {
    ($(#[$doc:meta])* fn $lookup:ident($ty:ty) { $($name:ident = $value:literal,)* }) => {
        // Some are only met by their value, in the function.
        $(#[allow(dead_code)] pub const $name: $ty = $value;)*
        $(#[$doc])*
        pub fn $lookup(code: $ty) -> Option<&'static str> {
            match code {
                $($value => Some(stringify!($name)),)*
                _ => None,
            }
        }
    };
}


named_codes! {
    /// The name of a `CMD_*` command code, as found in a `doCmd*` call.
    fn command_name(i16) {
        CMD_SYNC_DATA = 100,
        CMD_EQUIP = 101,
        CMD_EQUIP_OPTDEV = 102,
        CMD_SET_AND_FILL_LAYOUTS = 108,
        CMD_SET_ACTIVE_VEH_SEASON = 121,
        CMD_SYNC_SHOP = 300,
        CMD_BUY_VEHICLE = 301,
        CMD_SELL_MULTIPLE_ITEMS = 310,
        CMD_PRB_JOIN = 400,
        CMD_PRB_LEAVE = 401,
        CMD_PRB_READY = 402,
        CMD_PRB_NOT_READY = 403,
        CMD_PRB_ASSIGN = 404,
        CMD_PRB_SWAP_TEAM = 405,
        CMD_PRB_CH_ARENA = 406,
        CMD_PRB_CH_ROUND = 407,
        CMD_PRB_OPEN = 408,
        CMD_PRB_CH_COMMENT = 409,
        CMD_PRB_CH_ARENAVOIP = 410,
        CMD_PRB_TEAM_READY = 411,
        CMD_PRB_TEAM_NOT_READY = 412,
        CMD_PRB_KICK = 414,
        CMD_REQ_SERVER_STATS = 501,
        CMD_REQ_QUEUE_INFO = 502,
        CMD_REQ_PREBATTLES = 520,
        CMD_SYNC_DOSSIERS = 600,
        CMD_ENQUEUE_IN_BATTLE_QUEUE = 700,
        CMD_DEQUEUE_FROM_BATTLE_QUEUE = 701,
        CMD_ADD_INT_USER_SETTINGS = 1600,
        CMD_DEL_INT_USER_SETTINGS = 1601,
        CMD_GET_AVATAR_SYNC = 1602,
        CMD_LOG_CLIENT_XMPP_EVENTS = 1604,
        CMD_RESET_SESSION_STAT = 10035,
        CMD_EQUIP_OPT_DEVS_SEQUENCE = 10060,
        CMD_SET_CUSTOM_ROLE_SLOT = 10080,
    }
}


#[cfg(test)]
mod tests {

    use super::*;

    /// What the proxy is told of the commands is what the server takes them for.
    #[test]
    fn same_as_the_proxy() {

        let names = include_str!("../../data/proxy/names.csv");
        let mut commands = 0;
        for line in names.lines().filter_map(|line| line.strip_prefix("command,")) {
            let (code, name) = line.split_once(',').unwrap();
            if let Some(own_name) = command_name(code.parse().unwrap()) {
                assert_eq!(own_name, name);
                commands += 1;
            }
        }

        assert!(commands > 30, "{commands}");

        for (code, name) in [(RES_FAILURE, "RES_FAILURE"), (RES_SUCCESS, "RES_SUCCESS"), (RES_STREAM, "RES_STREAM"), (RES_CACHE, "RES_CACHE")] {
            assert!(names.contains(&format!("command_result,{code},{name}\n")), "{name}");
        }

    }

}
