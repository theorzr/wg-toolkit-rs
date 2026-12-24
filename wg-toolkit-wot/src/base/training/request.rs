//! What a base app keeps of the requests its players make of the `training` global, see
//! [`TrainingRequests`]: the calls each makes once out of its prebattle, and the lists
//! each client is sent, no more often than [`PREBATTLE_LIST_INTERVAL`].

use std::time::{Duration, Instant};
use std::collections::HashMap;

use wgtk::app::base::ClientKey;
use wgtk::db::AccountId;

use crate::res::schema;


/// The least time between two prebattle lists sent to a client, a request sooner being
/// answered once it is over. Our choice: each of the client's list requesters (its
/// prebattle mode's, each mode selector's) asks again 5 s after any list it gets, so
/// answering every request at once would multiply them each round. A requester asking
/// gets a list, or waits for one forever.
const PREBATTLE_LIST_INTERVAL: Duration = Duration::from_secs(1);


/// The requests of a base app's players to the `training` global, see the module's
/// documentation.
#[derive(Debug)]
pub struct TrainingRequests {
    /// The call to the training global each player makes once out of its prebattle,
    /// which it leaves first, by account id.
    after_leave: HashMap<AccountId, schema::TrainingCluster>,
    /// When each client was last sent a prebattle list.
    listed: HashMap<ClientKey, Instant>,
    /// The prebattle list requests each client made too soon after its last list, one
    /// per request id, answered once [`PREBATTLE_LIST_INTERVAL`] is over.
    lists_due: HashMap<ClientKey, Vec<PrebattleListRequest>>,
}

/// A prebattle list request of a client answered later, see
/// [`PREBATTLE_LIST_INTERVAL`].
#[derive(Debug)]
pub struct PrebattleListRequest {
    /// Its request id, which its answer goes to.
    request_id: i16,
    /// What it asks, `[prebattle type, sort key, idle only, first, last]`.
    args: Vec<i32>,
}

impl TrainingRequests {

    /// No request yet.
    pub fn new() -> Self {
        Self {
            after_leave: HashMap::new(),
            listed: HashMap::new(),
            lists_due: HashMap::new(),
        }
    }

    /// The player of this account id makes this call once out of its prebattle.
    pub fn add_after_leave(&mut self, account_id: AccountId, call: schema::TrainingCluster) {
        self.after_leave.insert(account_id, call);
    }

    /// Take out the call the player of this account id makes once out of its
    /// prebattle, if any.
    pub fn take_after_leave(&mut self, account_id: AccountId) -> Option<schema::TrainingCluster> {
        self.after_leave.remove(&account_id)
    }

    /// Whether the client was sent a list less than [`PREBATTLE_LIST_INTERVAL`] ago.
    pub fn just_listed(&self, client: ClientKey) -> bool {
        self.listed.get(&client)
            .is_some_and(|listed| listed.elapsed() < PREBATTLE_LIST_INTERVAL)
    }

    /// The client's list request is answered once its interval is over, replacing an
    /// earlier one of the same id.
    pub fn delay_list(&mut self, client: ClientKey, request_id: i16, args: &[i32]) {
        let due = self.lists_due.entry(client).or_default();
        due.retain(|request| request.request_id != request_id);
        due.push(PrebattleListRequest { request_id, args: args.to_vec() });
    }

    /// The client was sent a list now.
    pub fn listed(&mut self, client: ClientKey) {
        self.listed.insert(client, Instant::now());
    }

    /// The clients whose delayed list requests are due.
    pub fn due_clients(&self) -> Vec<ClientKey> {
        self.lists_due.keys()
            .copied()
            .filter(|client| !self.just_listed(*client))
            .collect()
    }

    /// Take out the client's delayed list requests.
    pub fn take_due_lists(&mut self, client: ClientKey) -> Vec<PrebattleListRequest> {
        self.lists_due.remove(&client).unwrap_or_default()
    }

    /// The client left: its lists are forgotten.
    pub fn forget_lists(&mut self, client: ClientKey) {
        self.listed.remove(&client);
        self.lists_due.remove(&client);
    }

}

impl PrebattleListRequest {

    /// Its request id.
    pub fn request_id(&self) -> i16 {
        self.request_id
    }

    /// What it asks.
    pub fn args(&self) -> &[i32] {
        &self.args
    }

}
