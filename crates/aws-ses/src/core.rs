//! The state SES owns, one actor for every region and both APIs, and the dispatch from an operation to the code that does it.

use std::sync::Arc;

use aws_peers::{Mode, Peers};
use aws_wire::ApiError;
use aws_wire::service::Call;
use doze_runtime::{Clock, Ctx};
use doze_store::records::Records;
use doze_store::rows::RowTable;
use doze_store::{Ack, Db, StoreError};
use serde_json::Value;

use crate::api::Api;
use crate::deliver::Outbound;
use crate::model::{
    Account, ConfigSet, Contact, ContactList, DkimKeys, Identity, Mail, Suppressed, Template,
};
use crate::settings::Settings;

pub(crate) const FILE: &str = "ses.redb";
const IDENTITIES: &str = "identities";
const TEMPLATES: &str = "templates";
const SETS: &str = "configuration_sets";
const SUPPRESSED: &str = "suppressed";
const LISTS: &str = "contact_lists";
const CONTACTS: &str = "contacts";
const ACCOUNTS: &str = "accounts";
const MAIL: &str = "mail";
/// Added after the others: a file written before it has none, and opens with every identity on the default key length.
const DKIM_KEYS: &str = "dkim_keys";
/// The bytes of each sent message, by message id: never loaded, read when a message is opened.
pub(crate) const RAW: &str = "raw";
/// The version of every record here. A change of a record's shape is a new version with a branch that reads the old one.
const VERSION: u8 = 1;

/// What the host hands SES in its context: the bus, and its settings.
#[derive(Debug)]
pub(crate) struct Ext {
    pub(crate) peers: Option<Arc<Peers>>,
    pub(crate) settings: Arc<Settings>,
}

/// Every region of SES. Owned by one task, so no operation needs a lock.
#[derive(Debug)]
pub(crate) struct Core {
    /// Its own rest, for a save it waits for itself (`aws-actor`); none when opened outside the service (tests).
    pub(crate) reopen: Option<aws_actor::Reopen>,
    pub(crate) identities: Records<Identity>,
    /// The key lengths of the identities that were given one, under their identity's key.
    pub(crate) dkim_keys: Records<DkimKeys>,
    pub(crate) templates: Records<Template>,
    pub(crate) sets: Records<ConfigSet>,
    pub(crate) suppressed: Records<Suppressed>,
    pub(crate) lists: Records<ContactList>,
    pub(crate) contacts: Records<Contact>,
    pub(crate) accounts: Records<Account>,
    pub(crate) mail: Records<Mail>,
    pub(crate) raw: RowTable,
    pub(crate) peers: Option<Arc<Peers>>,
    pub(crate) settings: Arc<Settings>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) db: Option<Db>,
    /// The bytes of the kept messages, counted as they come and go.
    pub(crate) mail_bytes: u64,
    /// What the calls so far asked to be done off the actor: events to publish, copies to relay.
    pub(crate) outbound: Vec<Outbound>,
}

/// What the actor is asked.
#[derive(Debug)]
pub(crate) enum Ask {
    /// A call from the wire (or the peer bus), through one API or the other.
    Call(Box<Call>, Api),
    /// From the test endpoint, the console or `doze-cloud aws data`.
    Local(Box<crate::local::LocalCall>),
    /// From `doze-cloud aws data`.
    Data(Box<aws_actor::DataCall>),
}

/// What the actor answers: the reply, the commit it must wait for, and what to do once it is on disk.
#[derive(Debug)]
pub(crate) struct Answer {
    pub(crate) reply: Result<Value, ApiError>,
    pub(crate) durable: Option<Ack>,
    pub(crate) outbound: Vec<Outbound>,
    /// Bytes a local question asked for (a message, an attachment), with their content type.
    pub(crate) file: Option<(String, Vec<u8>)>,
}

impl doze_runtime::Service for Core {
    type Request = Ask;
    type Response = Answer;
    type Error = StoreError;

    async fn open(ctx: &Ctx, _name: &'static str) -> Result<Self, StoreError> {
        let ext = ctx
            .ext
            .as_ref()
            .and_then(|e| Arc::clone(e).downcast::<Ext>().ok());
        let (peers, settings) = ext.map_or_else(
            || (None, Arc::new(Settings::default())),
            |e| (e.peers.clone(), Arc::clone(&e.settings)),
        );
        let mut core = Self::open_in(&ctx.dir, Arc::clone(&ctx.clock), peers, settings)?;
        core.reopen = Some(aws_actor::Reopen::new(ctx, "ses", ""));
        Ok(core)
    }

    async fn handle(&mut self, ask: Ask) -> Answer {
        let (call, api) = match ask {
            Ask::Call(call, api) => (*call, api),
            Ask::Local(local) => return self.local(*local).await,
            Ask::Data(data) => {
                let data = *data;
                let reply = self.data(&data.region, data.ask).await;
                // WHY: the asker went away; the work is done either way.
                drop(data.reply.send(reply));
                return self.answer(Ok(Value::Null));
            }
        };
        if let Some(peers) = self.peers.clone()
            && peers.mode() != Mode::Off
            && let Err(refusal) = peers
                .authorize(&call.caller, crate::authz::need(&call, api))
                .await
        {
            return self.answer(Err(refusal));
        }
        let reply = match self.unknown_reference(&call, api).await {
            Some(refusal) => Err(refusal),
            None => self.dispatch(&call, api),
        };
        self.answer(reply)
    }

    async fn close(self) {
        if let Some(db) = self.db {
            db.close();
        }
    }
}

impl Core {
    pub(crate) fn open_in(
        dir: &std::path::Path,
        clock: Arc<dyn Clock>,
        peers: Option<Arc<Peers>>,
        settings: Arc<Settings>,
    ) -> Result<Self, StoreError> {
        let db = Db::open(
            dir,
            FILE,
            &[
                IDENTITIES, TEMPLATES, SETS, SUPPRESSED, LISTS, CONTACTS, ACCOUNTS, MAIL,
                DKIM_KEYS, RAW,
            ],
        )?;
        let read = db.read()?;
        let mut core = Self::empty(clock, peers, settings, false);
        core.identities = Records::load(IDENTITIES, "identity", VERSION, &read)?;
        core.templates = Records::load(TEMPLATES, "template", VERSION, &read)?;
        core.sets = Records::load(SETS, "configuration set", VERSION, &read)?;
        core.suppressed = Records::load(SUPPRESSED, "suppressed address", VERSION, &read)?;
        core.lists = Records::load(LISTS, "contact list", VERSION, &read)?;
        core.contacts = Records::load(CONTACTS, "contact", VERSION, &read)?;
        core.accounts = Records::load(ACCOUNTS, "account", VERSION, &read)?;
        core.mail = Records::load(MAIL, "sent message", VERSION, &read)?;
        core.dkim_keys = Records::load_or_new(DKIM_KEYS, "DKIM key length", VERSION, &read)?;
        drop(read);
        core.mail_bytes = core.mail.iter().map(|(_, m)| m.size).sum();
        core.db = Some(db);
        Ok(core)
    }

    /// SES with nothing in it; `in_memory` when there is no disk behind it (the rules alone are under test).
    pub(crate) fn empty(
        clock: Arc<dyn Clock>,
        peers: Option<Arc<Peers>>,
        settings: Arc<Settings>,
        in_memory: bool,
    ) -> Self {
        Self {
            reopen: None,
            identities: Records::new(IDENTITIES, "identity", VERSION),
            dkim_keys: Records::new(DKIM_KEYS, "DKIM key length", VERSION),
            templates: Records::new(TEMPLATES, "template", VERSION),
            sets: Records::new(SETS, "configuration set", VERSION),
            suppressed: Records::new(SUPPRESSED, "suppressed address", VERSION),
            lists: Records::new(LISTS, "contact list", VERSION),
            contacts: Records::new(CONTACTS, "contact", VERSION),
            accounts: Records::new(ACCOUNTS, "account", VERSION),
            mail: Records::new(MAIL, "sent message", VERSION),
            raw: RowTable::new(RAW, in_memory),
            peers,
            settings,
            clock,
            db: None,
            mail_bytes: 0,
            outbound: Vec::new(),
        }
    }

    pub(crate) fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    /// The reply, with what the call changed sent to the writer and what it asked to be done taken along.
    pub(crate) fn answer(&mut self, mut reply: Result<Value, ApiError>) -> Answer {
        let durable = match self.flush() {
            Ok(ack) => ack,
            Err(e) => {
                reply = Err(ApiError::internal(format!("could not save: {e}")));
                None
            }
        };
        Answer {
            reply,
            durable,
            outbound: std::mem::take(&mut self.outbound),
            file: None,
        }
    }

    /// Sends what the last call changed to the writer; the [`Ack`] resolves when it is on disk.
    pub(crate) fn flush(&mut self) -> Result<Option<Ack>, StoreError> {
        let changes = vec![
            self.identities.stage()?,
            self.templates.stage()?,
            self.sets.stage()?,
            self.suppressed.stage()?,
            self.lists.stage()?,
            self.contacts.stage()?,
            self.accounts.stage()?,
            self.mail.stage()?,
            self.dkim_keys.stage()?,
        ];
        let rows = vec![self.raw.stage()];
        Ok(self
            .db
            .as_ref()
            .and_then(|db| db.submit_with_rows(changes, rows)))
    }

    /// Runs a call of either API.
    pub(crate) fn dispatch(&mut self, call: &Call, api: Api) -> Result<Value, ApiError> {
        match api {
            Api::V1 => crate::v1::dispatch(self, call),
            Api::V2 => crate::v2::dispatch(self, call),
        }
    }
}
