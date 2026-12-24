//! The check of the players' accounts as they log in, on a thread of its own: hashing a
//! password is slow on purpose, and the login app answers others meanwhile. A login of a
//! new name creates its account, with the password it gives.

use std::net::SocketAddr;
use std::thread;
use std::io;

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use crossbeam_channel::{Receiver, Sender};
use rsa::rand_core::OsRng;
use tracing::{info, warn};
use argon2::Argon2;

use wgtk::app::login::element::LoginError;

use crate::database::{Account, Database};
use crate::base::{PlayerRole, PlayerRoleRule};
use crate::CliResult;


/// How many characters a new account's name has at least and at most, as the game's names.
const NAME_LEN_MIN: usize = 3;
/// See [`NAME_LEN_MIN`].
const NAME_LEN_MAX: usize = 24;
/// How many account ids there are: base apps give each account an entity id of its own
/// from it, in a range this long, see `FIRST_ACCOUNT_ENTITY_ID`.
const ACCOUNT_IDS: u64 = 0x3F00_0000;


/// The thread checking the accounts, as the login app asks it.
#[derive(Debug)]
pub struct AccountChecker {
    /// The logins to check.
    logins: Sender<AccountLogin>,
    /// Those checked, in the same order.
    checked: Receiver<CheckedLogin>,
}

/// A client logging in, its account to be checked. It isn't `Debug`, to keep the password
/// out of the logs.
pub struct AccountLogin {
    /// Where the client is.
    pub addr: SocketAddr,
    /// The key its channel is encrypted with.
    pub blowfish_key: Vec<u8>,
    /// The name it logs in with, empty if it gave none.
    pub name: String,
    /// The password it logs in with, empty if it gave none.
    pub password: String,
}

/// A client whose account was checked.
#[derive(Debug)]
pub struct CheckedLogin {
    /// Where the client is.
    pub addr: SocketAddr,
    /// The key its channel is encrypted with.
    pub blowfish_key: Vec<u8>,
    /// Its account, or why its login is refused.
    pub account: Result<Account, LoginError>,
}

/// The accounts, checked by the thread.
#[derive(Debug)]
struct Accounts {
    /// The database they are in.
    database: Database,
    /// The roles given to the accounts as they are created.
    role_rules: Vec<PlayerRoleRule>,
}

impl AccountChecker {

    /// Start the thread, on this database. The accounts these rules name have
    /// their role from now on, those not created yet as they are.
    pub fn start(database: Database, role_rules: Vec<PlayerRoleRule>) -> CliResult<Self> {

        let accounts = Accounts::new(database, role_rules)
            .map_err(|e| format!("Failed to give the accounts their roles: {e}"))?;

        let (logins, logins_receiver) = crossbeam_channel::unbounded::<AccountLogin>();
        let (checked_sender, checked) = crossbeam_channel::unbounded();
        thread::Builder::new()
            .name("account-checker".to_string())
            .spawn(move || accounts.run(logins_receiver, checked_sender))
            .map_err(|e: io::Error| format!("Failed to start the thread checking the accounts: {e}"))?;

        Ok(Self { logins, checked })

    }

    /// Ask to check the account of a client logging in, see [`Self::poll`]. False if the
    /// thread stopped.
    pub fn check(&self, login: AccountLogin) -> bool {
        self.logins.send(login).is_ok()
    }

    /// The next client whose account is checked, if any is yet.
    pub fn poll(&self) -> Option<CheckedLogin> {
        self.checked.try_recv().ok()
    }

}

impl Accounts {

    /// The accounts of this database, those these rules name having their role.
    fn new(database: Database, role_rules: Vec<PlayerRoleRule>) -> rusqlite::Result<Self> {

        for rule in &role_rules {
            if database.set_role(rule.name(), rule.role())? {
                info!(name = rule.name(), "Gave an account its role: {}", rule.role());
            } else {
                warn!(name = rule.name(), role = %rule.role(), "Kept a role for an account not created yet");
            }
        }

        Ok(Self { database, role_rules })

    }

    /// Check the logins until the login app stops.
    fn run(self, logins: Receiver<AccountLogin>, checked: Sender<CheckedLogin>) {
        for login in logins {

            let account = self.check(&login.name, &login.password)
                .unwrap_or_else(|e| {
                    warn!(name = login.name, "Failed to read an account: {e}");
                    Err(LoginError::DatabaseGeneralFailure)
                });

            if let Err(e) = &account {
                info!(addr = %login.addr, name = login.name, "Refused a login: {e:?}");
            }

            let sent = checked.send(CheckedLogin {
                addr: login.addr,
                blowfish_key: login.blowfish_key,
                account,
            });
            if sent.is_err() {
                return;
            }

        }
    }

    /// The account of this name, if this is its password, or a new one with it. Asterisks
    /// only are no password: a client remembering one shows them in its login form.
    fn check(&self, name: &str, password: &str) -> rusqlite::Result<Result<Account, LoginError>> {

        if password.bytes().all(|byte| byte == b'*') {
            return Ok(Err(LoginError::InvalidPassword));
        }

        if let Some(account) = self.database.account_of_name(name)? {
            return Ok(Self::verified(account, password));
        }
        if !Self::is_name_allowed(name) {
            return Ok(Err(LoginError::IllegalCharacters));
        }

        let salt = SaltString::generate(&mut OsRng);
        let password_hash = match Argon2::default().hash_password(password.as_bytes(), &salt) {
            Ok(password_hash) => password_hash.to_string(),
            Err(e) => {
                warn!(name, "Failed to hash a password: {e}");
                return Ok(Err(LoginError::DatabaseGeneralFailure));
            }
        };

        // Another login app may create it meanwhile, with another password.
        let created = self.database.create_account(name, &password_hash, self.new_role(name))?;
        let Some(account) = self.database.account_of_name(name)? else {
            return Ok(Err(LoginError::DatabaseGeneralFailure));
        };
        if !created {
            return Ok(Self::verified(account, password));
        }
        if account.id >= ACCOUNT_IDS {
            warn!(name, account_id = account.id, "Refused an account: no account id left");
            return Ok(Err(LoginError::DatabaseGeneralFailure));
        }

        info!(name, account_id = account.id, role = %account.role, "Created an account");
        Ok(Ok(account))

    }

    /// This account, if this is its password.
    fn verified(account: Account, password: &str) -> Result<Account, LoginError> {

        let verified = PasswordHash::new(&account.password_hash)
            .and_then(|hash| Argon2::default().verify_password(password.as_bytes(), &hash));

        match verified {
            Ok(()) => Ok(account),
            Err(argon2::password_hash::Error::Password) => Err(LoginError::InvalidPassword),
            Err(e) => {
                warn!(account_id = account.id, "Failed to check a password: {e}");
                Err(LoginError::DatabaseGeneralFailure)
            }
        }

    }

    /// Whether a new account may have this name: of ASCII letters, digits, `_`, `-` and
    /// `.`, neither too short nor too long.
    fn is_name_allowed(name: &str) -> bool {
        (NAME_LEN_MIN..=NAME_LEN_MAX).contains(&name.len())
            && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
    }

    /// The role of a new account of this name: the last rule's naming it, else a player's.
    fn new_role(&self, name: &str) -> PlayerRole {
        self.role_rules.iter()
            .rfind(|rule| rule.name().eq_ignore_ascii_case(name))
            .map_or(PlayerRole::Player, PlayerRoleRule::role)
    }

}


#[cfg(test)]
mod tests {

    use std::path::Path;

    use super::*;

    /// The accounts of an empty database, with these roles.
    fn accounts(role_rules: &[&str]) -> Accounts {
        let role_rules = role_rules.iter().map(|rule| rule.parse().unwrap()).collect();
        Accounts::new(Database::open(Path::new(":memory:")).unwrap(), role_rules).unwrap()
    }

    /// The account this name and password log into.
    fn login(accounts: &Accounts, name: &str, password: &str) -> Result<Account, LoginError> {
        accounts.check(name, password).unwrap()
    }

    /// The first login creates the account, the next ones need its password.
    #[test]
    fn password_login() {

        let accounts = accounts(&[]);
        assert_eq!(login(&accounts, "Theo", ""), Err(LoginError::InvalidPassword));
        assert_eq!(login(&accounts, "Theo", "******"), Err(LoginError::InvalidPassword));
        let created = login(&accounts, "Theo", "secret").unwrap();
        assert_eq!(created.role, PlayerRole::Player);
        assert!(!created.password_hash.contains("secret"));

        assert_eq!(login(&accounts, "theo", "secret"), Ok(created));
        assert_eq!(login(&accounts, "Theo", "other"), Err(LoginError::InvalidPassword));

    }

    /// A name given a role has it as its account is created.
    #[test]
    fn role_of_new_account() {
        let accounts = accounts(&["Theo=dev"]);
        assert_eq!(login(&accounts, "theo", "secret").unwrap().role, PlayerRole::Dev);
    }

    /// Names are as the game's.
    #[test]
    fn allowed_names() {
        assert!(Accounts::is_name_allowed("Theo_Rz-2.0"));
        assert!(!Accounts::is_name_allowed("Th"));
        assert!(!Accounts::is_name_allowed("Theo Rz"));
        assert!(!Accounts::is_name_allowed("<b>Theo"));
        assert!(!Accounts::is_name_allowed(&"a".repeat(25)));
    }

}
