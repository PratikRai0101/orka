//! Shares after every short sequence of what can happen to a pulled
//! instruction file or skill, and after a seeded sample of longer ones,
//! checked step by step against a model. The model tracks what each place
//! holds and what thencee's record says of it, and the README's table "When
//! a share names an item, stops, or notes it" decides what a share does.
//!
//! By default it runs every sequence of up to 2 operations and 40 sampled
//! ones of 3 to 6, for one instruction file and one skill, in governed and
//! ungoverned projects, with and without a file of yours there first. With
//! `THENCEE_SEQUENCES=all` it runs every sequence of up to 3 operations and
//! 500 sampled ones of 4 to 6. `THENCEE_SEQUENCES_SEED` picks the sample,
//! and `THENCEE_SEQUENCES_SAMPLE` how many it has.

// Release builds ignore THENCEE_TEST_HOME, so these tests would use your
// real ~/.thencee and keychain. They build only without --release.
#![cfg(debug_assertions)]

mod common;

use common::*;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
    sync::{Arc, Mutex},
    thread,
};

const PROJECT: &str = "6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";
const OTHER: &str = "8e000000-0000-4000-8000-000000000001";
const SOURCE: &str = "a3b2c1d0-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
const AGENTS: &str = "3c000000-0000-4000-8000-000000000001";
const SKILL: &str = "4d000000-0000-4000-8000-000000000001";
/// Where an ungoverned project's instruction file goes in thencee's memory
/// folder too.
const MEMORY_COPY: &str = ".thencee/memory/instructions/AGENTS.md";
const SKILL_PLACES: [&str; 2] = [".agents/skills/review", ".claude/skills/review"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Instruction,
    Skill,
}

/// The item, the project, and what is at its place before the first pull.
#[derive(Clone, Copy, Debug)]
struct Config {
    kind: Kind,
    governed: bool,
    /// A file of yours at the item's place, or nothing.
    yours: bool,
}

impl Config {
    fn all() -> Vec<Config> {
        let mut all = Vec::new();
        for kind in [Kind::Instruction, Kind::Skill] {
            for governed in [false, true] {
                for yours in [false, true] {
                    all.push(Config {
                        kind,
                        governed,
                        yours,
                    });
                }
            }
        }
        all
    }

    fn item(self) -> &'static str {
        match self.kind {
            Kind::Instruction => AGENTS,
            Kind::Skill => SKILL,
        }
    }

    fn places(self) -> &'static [&'static str] {
        match self.kind {
            Kind::Instruction => &["AGENTS.md"],
            Kind::Skill => &SKILL_PLACES,
        }
    }

    /// Where a pull stages the item.
    fn copy(self) -> &'static str {
        match self.kind {
            Kind::Instruction => "AGENTS.md.incoming",
            Kind::Skill => ".thencee/incoming/skills/review",
        }
    }

    /// Whether pulls also write the item to thencee's memory folder.
    fn memory(self) -> bool {
        self.kind == Kind::Instruction && !self.governed
    }

    /// Whether pulls stage the item for review, and never write it.
    fn review(self) -> bool {
        self.kind == Kind::Instruction && self.governed
    }
}

/// What a place holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Text {
    /// The team's version, exactly.
    Team(u32),
    /// Text of yours, each new.
    Mine(u32),
}

/// The files of `text` for an item of `kind`, relative to its place, an
/// empty path for the file itself, with whether each is executable. Even
/// versions of the skill have one file more.
fn files_of(kind: Kind, text: Text) -> Vec<(String, String, bool)> {
    match (kind, text) {
        (Kind::Instruction, Text::Team(n)) => {
            vec![(String::new(), format!("Team rules v{n}.\n"), false)]
        }
        (Kind::Instruction, Text::Mine(n)) => {
            vec![(String::new(), format!("My rules {n}.\n"), false)]
        }
        (Kind::Skill, Text::Team(n)) => {
            let mut files = vec![
                ("SKILL.md".to_owned(), format!("Review v{n}.\n"), false),
                ("scripts/check.sh".to_owned(), "exit 0\n".to_owned(), true),
            ];
            if n % 2 == 0 {
                files.push(("notes.md".to_owned(), format!("Notes v{n}.\n"), false));
            }
            files
        }
        (Kind::Skill, Text::Mine(n)) => {
            vec![("SKILL.md".to_owned(), format!("My review {n}.\n"), false)]
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Visible,
    Hidden,
    Deleted,
}

/// What can happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    /// A pull of the linked project.
    Pull,
    /// A pull that stops after it writes its files, before it saves its
    /// record again, as one killed there.
    Stop,
    /// The team publishes a new version.
    Update,
    /// The project no longer shows you the item.
    Hide,
    /// The team deletes it.
    Delete,
    /// You rename the staged copy into the place.
    Take,
    /// You copy it there instead.
    Copy,
    /// You write text of yours at the place.
    Edit,
    /// You delete the staged copy.
    Drop,
    /// You link the checkout to the other project, or back.
    Relink,
}

const OPS: [Op; 10] = [
    Op::Pull,
    Op::Stop,
    Op::Update,
    Op::Hide,
    Op::Delete,
    Op::Take,
    Op::Copy,
    Op::Edit,
    Op::Drop,
    Op::Relink,
];

/// What thencee's record says of a place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Record {
    /// The version thencee wrote there.
    ours: Option<u32>,
    /// Whether it is the item, as a pull wrote it, or found there what
    /// thencee staged for it.
    item: bool,
}

/// What a pull that stopped was writing. Each later load of the record
/// takes it as written where the checkout holds it then.
#[derive(Clone, Copy, Debug, Default)]
struct Pending {
    /// The version it wrote at the item's places.
    place: Option<u32>,
    /// The version it wrote to thencee's memory folder.
    memory: Option<u32>,
    /// The version it staged.
    staged: Option<u32>,
    /// Whether it found there the copy the last pull staged, which you took.
    taken: bool,
}

/// The checkout and the service as the model sees them.
#[derive(Clone, Debug)]
struct Model {
    config: Config,
    /// Linked to the item's project, or to the other one.
    linked: bool,
    version: u32,
    access: Access,
    /// What the item's places hold: a skill's two copies always hold the same.
    place: Option<Text>,
    record: Record,
    /// The version in thencee's memory folder, and whether the record has it.
    memory: Option<u32>,
    memory_recorded: bool,
    /// The staged copy, and the version the record says thencee staged.
    copy: Option<u32>,
    staged: Option<u32>,
    pending: Option<Pending>,
    edits: u32,
}

impl Model {
    fn new(config: Config) -> Model {
        Model {
            config,
            linked: true,
            version: 1,
            access: Access::Visible,
            place: config.yours.then_some(Text::Mine(0)),
            record: Record::default(),
            memory: None,
            memory_recorded: false,
            copy: None,
            staged: None,
            pending: None,
            edits: 0,
        }
    }

    /// Whether `op` changes anything now: sequences with one that doesn't
    /// are the same as those without it.
    fn changes(&self, op: Op) -> bool {
        match op {
            Op::Update | Op::Hide | Op::Delete => self.access == Access::Visible,
            Op::Take | Op::Drop => self.copy.is_some(),
            Op::Copy => self
                .copy
                .is_some_and(|copy| self.place != Some(Text::Team(copy))),
            Op::Pull | Op::Stop | Op::Edit | Op::Relink => true,
        }
    }

    fn apply(&mut self, op: Op) {
        match op {
            Op::Pull => self.pull(false),
            Op::Stop => self.pull(true),
            Op::Update => self.version += 1,
            Op::Hide => self.access = Access::Hidden,
            Op::Delete => self.access = Access::Deleted,
            Op::Take => self.place = self.copy.take().map(Text::Team),
            Op::Copy => self.place = self.copy.map(Text::Team),
            Op::Edit => {
                self.edits += 1;
                self.place = Some(Text::Mine(self.edits));
            }
            Op::Drop => self.copy = None,
            Op::Relink => self.linked = !self.linked,
        }
    }

    /// The record as a load finds it: what a pull that stopped was writing
    /// counts where the checkout holds it. A place it wrote that holds
    /// anything else is the item, but not thencee's file, and a staged copy
    /// counts if it is there or gone, not if it changed.
    fn settled(&self) -> Model {
        let mut model = self.clone();
        let Some(pending) = model.pending.take() else {
            return model;
        };
        if let Some(version) = pending.place {
            if model.place == Some(Text::Team(version)) {
                model.record = Record {
                    ours: Some(version),
                    item: true,
                };
            } else if model.place.is_some() {
                model.record.item = true;
            }
        }
        if pending.memory.is_some() && model.memory == pending.memory {
            model.memory_recorded = true;
        }
        model.record.item |= pending.taken;
        if let Some(version) = pending.staged {
            if model.copy.is_none() || model.copy == Some(version) {
                model.staged = Some(version);
            }
        }
        model
    }

    /// A pull of the linked project. One that is `stopped` changes the
    /// checkout as a whole one does, but its record is the one it loaded,
    /// with what it was writing pending.
    fn pull(&mut self, stopped: bool) {
        *self = self.settled();
        let mut pending = Pending::default();
        if !self.linked || self.access == Access::Hidden {
            self.left_out(stopped);
        } else if self.access == Access::Deleted {
            self.deleted(stopped);
        } else {
            self.pulled(stopped, &mut pending);
        }
        self.pending = stopped.then_some(pending);
    }

    /// A pull of the item's project that has the item.
    fn pulled(&mut self, stopped: bool, pending: &mut Pending) {
        let version = self.version;
        let review = self.config.review();
        if self.config.memory() && self.memory != Some(version) {
            self.memory = Some(version);
            match stopped {
                true => pending.memory = Some(version),
                false => self.memory_recorded = true,
            }
        }
        let before = self.staged;
        let stages = match self.place {
            None if review => true,
            None => {
                self.write(stopped, pending);
                false
            }
            // It has the team's text: the item if a pull wrote it, or you
            // took it from what the last pull staged, or it was the item.
            Some(Text::Team(held)) if held == version => {
                if !stopped {
                    let ours = self.record.ours;
                    let again = ours == Some(version)
                        || ours.is_some() && !review && before == Some(version);
                    self.record = Record {
                        ours: again.then_some(version),
                        item: self.record.item || before == Some(version) || again,
                    };
                }
                false
            }
            Some(text) => {
                let thencees = !review && self.record.ours.map(Text::Team) == Some(text);
                if thencees {
                    self.write(stopped, pending);
                    false
                } else {
                    // Staged beside it: the place stays the item if it was,
                    // and becomes it if it holds what the last pull staged.
                    let took = before.map(Text::Team) == Some(text);
                    match stopped {
                        true => pending.taken = took,
                        false => self.record.item |= took || self.record.ours.is_some(),
                    }
                    true
                }
            }
        };
        if stages {
            match self.copy {
                Some(copy) if copy == version && before == Some(version) => {}
                Some(copy) if before == Some(copy) => self.copy = Some(version),
                None => self.copy = Some(version),
                Some(_) => panic!("the model never has a staged copy that its record doesn't name"),
            }
            if stopped {
                if before != Some(version) {
                    pending.staged = Some(version);
                }
            } else {
                self.staged = Some(version);
                if self.place.is_none() {
                    self.record = Record::default();
                }
            }
        } else {
            // Nothing staged: a staged copy nobody changed goes.
            if before.is_some() && self.copy == before {
                self.copy = None;
            }
            if !stopped {
                self.staged = None;
            }
        }
    }

    fn write(&mut self, stopped: bool, pending: &mut Pending) {
        self.place = Some(Text::Team(self.version));
        match stopped {
            true => pending.place = Some(self.version),
            false => {
                self.record = Record {
                    ours: Some(self.version),
                    item: true,
                }
            }
        }
    }

    /// A pull that leaves the item out: of the other project, or one that no
    /// longer shows you the item. Everything stays, and a place stays the
    /// item while it is there.
    fn left_out(&mut self, stopped: bool) {
        if stopped {
            return;
        }
        if self.place.is_none() {
            self.record = Record::default();
        }
        if self.memory.is_none() {
            self.memory_recorded = false;
        }
    }

    /// A pull of the item's project after the team deleted it. What thencee
    /// wrote goes, unless one of its files changed, which keeps it all, and
    /// so does the staged copy, unless it changed. A staged copy you took
    /// stays, and stays the item.
    fn deleted(&mut self, stopped: bool) {
        let ours = self.record.ours;
        let changed = self.record.item
            && ours.is_some()
            && self.place.is_some()
            && self.place != ours.map(Text::Team);
        if self.record.item && !changed && ours.is_some() && self.place.is_some() {
            self.place = None;
        }
        if self.memory_recorded && !changed && self.memory.is_some() {
            self.memory = None;
        }
        let took = self.place.is_some() && self.place == self.staged.map(Text::Team);
        if self.copy.is_some() && self.copy == self.staged {
            self.copy = None;
        }
        if stopped {
            return;
        }
        if !changed {
            if self.place.is_none() || ours.is_some() {
                self.record = Record::default();
            }
            self.memory_recorded = false;
        }
        if took {
            self.record.item = true;
        }
        self.staged = None;
    }

    /// The places that hold the item, as the README's table says.
    fn holding(&self) -> Vec<&'static str> {
        let model = self.settled();
        let mut places = Vec::new();
        if model.memory_recorded {
            places.push(MEMORY_COPY);
        }
        let took = model.place.is_some() && model.place == model.staged.map(Text::Team);
        let moved = model.config.governed
            && model.staged.is_some()
            && model.copy != model.staged
            && model.place.is_some();
        if model.record.item || took || moved {
            places.extend(model.config.places());
        }
        places.sort();
        places
    }

    /// What a share from the checkout's root to the item's project does.
    fn share(&self) -> Shared {
        let places = self.holding();
        if places.is_empty() {
            return Shared::Sent {
                named: false,
                notes: Vec::new(),
            };
        }
        let (what, it, source) = match places.as_slice() {
            [place] => (
                format!("the shared item thencee pulled to {place}"),
                "it",
                "a source",
            ),
            _ => (
                format!("the shared items thencee pulled to {}", places.join(", ")),
                "them",
                "sources",
            ),
        };
        match self.access {
            Access::Visible => Shared::Sent {
                named: true,
                notes: Vec::new(),
            },
            Access::Hidden if self.config.governed => Shared::Stopped(format!(
                "Can't share “next”: you can no longer read {what}, so thencee can't name {it} as \
                 {source}, and leaving {it} out could let more people read “next”. thencee sent \
                 nothing. If “next” doesn't draw on {it}, delete what thencee pulled there, pull, \
                 then share again."
            )),
            Access::Hidden => Shared::Sent {
                named: false,
                notes: vec![format!(
                    "The project no longer shows you {what}, so the share doesn't name {it} as \
                     {source}. Outside a governed project every member can read every item, so \
                     that changes no one's access."
                )],
            },
            Access::Deleted => Shared::Sent {
                named: false,
                notes: vec![format!(
                    "The team deleted {what}, so, as in Orka for Mac, the share doesn't name {it} \
                     as {source}."
                )],
            },
        }
    }
}

/// What a share did.
#[derive(Debug, PartialEq, Eq)]
enum Shared {
    /// Sent, naming the item as a source or not, with these notes.
    Sent { named: bool, notes: Vec<String> },
    /// Stopped and sent nothing, with this message.
    Stopped(String),
}

/// The fake service's side: the two projects and the item.
struct Feed {
    config: Config,
    version: u32,
    access: Access,
    blobs: BTreeMap<String, Vec<u8>>,
    /// What the last share sent.
    shared: Option<Value>,
}

impl Feed {
    fn resource(&self) -> Value {
        let files: Vec<Value> = files_of(self.config.kind, Text::Team(self.version))
            .into_iter()
            .map(|(path, text, executable)| {
                let path = if path.is_empty() { "content.md".to_owned() } else { path };
                json!({"path":path,"hash":digest(text.as_bytes()),"size":text.len(),"executable":executable})
            })
            .collect();
        let deleted = self.access == Access::Deleted;
        let revision = self.version + u32::from(deleted);
        match self.config.kind {
            Kind::Instruction => json!({
                "access":{"mode":"publish"},"deleted":deleted,"files":files,"kind":"memory",
                "logicalPath":"instructions/AGENTS.md","projectId":PROJECT,"resourceId":AGENTS,
                "revision":revision,"source":"shared","sourceId":SOURCE,"title":"AGENTS.md",
                "updatedAt":"2026-12-10T00:00:00Z","updatedBy":"Ada"
            }),
            Kind::Skill => json!({
                "access":{"mode":"publish"},"deleted":deleted,"files":files,"kind":"skill",
                "logicalPath":"review","projectId":PROJECT,"resourceId":SKILL,
                "revision":revision,"source":"shared","sourceId":SOURCE,"title":"review"
            }),
        }
    }

    fn publish(&mut self) {
        for (_, text, _) in files_of(self.config.kind, Text::Team(self.version)) {
            self.blobs
                .insert(digest(text.as_bytes()), text.into_bytes());
        }
    }
}

/// A fake service for one worker, reset for each sequence.
struct Service {
    server: Server,
    feed: Arc<Mutex<Feed>>,
}

impl Service {
    fn start() -> Service {
        let feed = Arc::new(Mutex::new(Feed {
            config: Config::all()[0],
            version: 1,
            access: Access::Visible,
            blobs: BTreeMap::new(),
            shared: None,
        }));
        let state = feed.clone();
        let server = Server::start(move |request| {
            let mut feed = state.lock().unwrap();
            let governed = feed.config.governed;
            let path = request.path();
            match (request.method.as_str(), path) {
                ("GET", "/v2/projects") => {
                    return reply(
                        200,
                        json!([
                            {"id":PROJECT,"name":"Team","governed":governed,"role":"owner","sources":[
                                {"id":SOURCE,"name":"app","remoteKey":remote_key("github.com/org/app")}
                            ]},
                            {"id":OTHER,"name":"Other team","governed":governed,"role":"owner","sources":[]}
                        ]),
                    )
                }
                ("GET", "/v2/sync/pull") => {
                    let events = match (request.query("projectId").as_deref(), feed.access) {
                        (Some(PROJECT), Access::Hidden) | (Some(OTHER), _) => Vec::new(),
                        (Some(PROJECT), _) => vec![json!({"resource":feed.resource()})],
                        _ => return reply(400, json!({"error":"Unknown project"})),
                    };
                    return reply(
                        200,
                        json!({"reset":true,"events":events,"hasMore":false,"cursor":1,"policyRevision":1,"governed":governed}),
                    );
                }
                ("GET", "/v2/cli/credential") => {
                    return reply(200, json!({"accountId":ACCOUNT,"grant":{"write":true}}))
                }
                ("GET", "/v2/projects/capabilities") => {
                    return reply(200, json!({"selectedSharing":1,"memoryHold":1}))
                }
                ("POST", "/v2/devices") | ("PUT", _) => return reply(200, json!({})),
                ("POST", "/v2/sharing/selected") => {
                    feed.shared = Some(request.json());
                    return reply(200, json!({"status":"published"}));
                }
                _ => {}
            }
            match path
                .strip_prefix(&format!("/v2/blobs/{PROJECT}/"))
                .and_then(|hash| feed.blobs.get(hash))
            {
                Some(content) => bytes(content),
                None => reply(404, json!({"error":"Not found"})),
            }
        });
        Service { server, feed }
    }

    fn reset(&self, config: Config) {
        let mut feed = self.feed.lock().unwrap();
        *feed = Feed {
            config,
            version: 1,
            access: Access::Visible,
            blobs: BTreeMap::new(),
            shared: None,
        };
        feed.publish();
    }
}

/// One sequence's checkout, with its home folder.
struct World<'a> {
    service: &'a Service,
    home: Home,
    checkout: Checkout,
    config: Config,
}

impl World<'_> {
    fn root(&self) -> &Path {
        &self.checkout.root
    }

    /// Writes `text` at each of the item's places, in place of what's there.
    fn put(&self, text: Text) {
        for place in self.config.places() {
            let target = self.root().join(place);
            let files = files_of(self.config.kind, text);
            if self.config.kind == Kind::Skill && matches!(text, Text::Team(_)) {
                let _ = fs::remove_dir_all(&target);
            }
            for (file, content, executable) in files {
                let path = if file.is_empty() {
                    target.clone()
                } else {
                    target.join(file)
                };
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, content).unwrap();
                set_executable(&path, executable);
            }
        }
    }

    /// Does `op` to the checkout or the service, which the `model` has before
    /// it. What went wrong, if anything did.
    fn act(&self, op: Op, model: &Model) -> Result<(), String> {
        let copy = self.root().join(self.config.copy());
        let place = self
            .root()
            .join(self.config.places()[self.config.places().len() - 1]);
        match op {
            Op::Pull => {
                let run = self.home.run(self.root(), &["pull", "--json"]);
                if run.code != 0 {
                    return Err(format!(
                        "the pull exited with {}: {}{}",
                        run.code, run.stdout, run.stderr
                    ));
                }
            }
            Op::Stop => {
                let run = self
                    .home
                    .run_with(self.root(), &["pull"], &[("THENCEE_TEST_STOP", "1")]);
                if run.code != 9 {
                    return Err(format!(
                        "the stopped pull exited with {}: {}{}",
                        run.code, run.stdout, run.stderr
                    ));
                }
            }
            Op::Update => {
                let mut feed = self.service.feed.lock().unwrap();
                feed.version += 1;
                feed.publish();
            }
            Op::Hide => self.service.feed.lock().unwrap().access = Access::Hidden,
            Op::Delete => self.service.feed.lock().unwrap().access = Access::Deleted,
            Op::Take | Op::Copy => {
                if self.config.kind == Kind::Skill {
                    for other in SKILL_PLACES {
                        let _ = fs::remove_dir_all(self.root().join(other));
                    }
                    copy_folder(&copy, &self.root().join(SKILL_PLACES[0]));
                    match op {
                        Op::Take => fs::rename(&copy, &place).unwrap(),
                        _ => copy_folder(&copy, &place),
                    }
                } else if op == Op::Take {
                    fs::rename(&copy, &place).unwrap();
                } else {
                    fs::copy(&copy, &place).unwrap();
                }
            }
            Op::Edit => {
                let (_, text, _) =
                    files_of(self.config.kind, Text::Mine(model.edits + 1)).remove(0);
                for place in self.config.places() {
                    let path = match self.config.kind {
                        Kind::Instruction => self.root().join(place),
                        Kind::Skill => self.root().join(place).join("SKILL.md"),
                    };
                    fs::create_dir_all(path.parent().unwrap()).unwrap();
                    fs::write(&path, &text).unwrap();
                }
            }
            Op::Drop => match self.config.kind {
                Kind::Skill => fs::remove_dir_all(&copy).unwrap(),
                Kind::Instruction => fs::remove_file(&copy).unwrap(),
            },
            Op::Relink => {
                let to = if model.linked { OTHER } else { PROJECT };
                let run = self.home.run(self.root(), &["link", "--project", to]);
                if run.code != 0 {
                    return Err(format!("link exited with {}: {}", run.code, run.stderr));
                }
            }
        }
        Ok(())
    }

    /// What is at `relative`: `None` for nothing, or the text it holds as
    /// the model names it.
    fn found(&self, relative: &str, model: Option<Text>) -> Result<Option<Text>, String> {
        let path = self.root().join(relative);
        if fs::symlink_metadata(&path).is_err() {
            return Ok(None);
        }
        let held = |text: Text| -> bool {
            files_of(self.config.kind, text)
                .iter()
                .all(|(file, content, _)| {
                    let path = if file.is_empty() {
                        path.clone()
                    } else {
                        path.join(file)
                    };
                    fs::read(&path).is_ok_and(|bytes| bytes == content.as_bytes())
                })
        };
        let files = match self.config.kind {
            Kind::Instruction => 1,
            Kind::Skill => walk(&path).len(),
        };
        match model {
            Some(Text::Team(n))
                if held(Text::Team(n))
                    && files == files_of(self.config.kind, Text::Team(n)).len() =>
            {
                Ok(Some(Text::Team(n)))
            }
            Some(Text::Mine(n)) if held(Text::Mine(n)) => Ok(Some(Text::Mine(n))),
            _ => Err(format!("{relative} holds {:?}", describe(&path))),
        }
    }

    /// What a share of a plan from the checkout's root to `project` did.
    fn share(&self, project: &str) -> Result<(Shared, Vec<String>), String> {
        self.service.feed.lock().unwrap().shared = None;
        self.checkout
            .write(".claude/plans/next.md", "Next steps.\n");
        let run = self.home.run(
            self.root(),
            &[
                "share",
                ".claude/plans/next.md",
                "--project",
                project,
                "--json",
            ],
        );
        let output: Value = serde_json::from_str(&run.stdout)
            .map_err(|_| format!("share printed no JSON: {}{}", run.stdout, run.stderr))?;
        let sent = self.service.feed.lock().unwrap().shared.take();
        match (run.code, sent) {
            (0, Some(sent)) => {
                let sources: Vec<String> = sent["resource"]["contextSources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|id| id.as_str().map(str::to_owned))
                    .collect();
                let notes = output["warnings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|note| note.as_str().map(str::to_owned))
                    .collect();
                Ok((
                    Shared::Sent {
                        named: sources.iter().any(|id| id == self.config.item()),
                        notes,
                    },
                    sources,
                ))
            }
            (1, None) => Ok((
                Shared::Stopped(
                    output["error"]["message"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                ),
                Vec::new(),
            )),
            (code, sent) => Err(format!(
                "share exited with {code}, sent {sent:?}: {}{}",
                run.stdout, run.stderr
            )),
        }
    }

    /// Whether the checkout, and shares to either project, are what the
    /// model says.
    fn check(&self, model: &Model) -> Result<(), String> {
        for place in self.config.places() {
            let found = self.found(place, model.place)?;
            if found != model.place {
                return Err(format!(
                    "{place} holds {found:?}, the model {:?}",
                    model.place
                ));
            }
        }
        let copy = self.found(self.config.copy(), model.copy.map(Text::Team))?;
        if copy != model.copy.map(Text::Team) {
            return Err(format!(
                "{} holds {copy:?}, the model {:?}",
                self.config.copy(),
                model.copy
            ));
        }
        if self.config.memory() {
            let held = fs::read_to_string(self.root().join(MEMORY_COPY)).ok();
            let wanted = model.memory.map(|n| format!("Team rules v{n}.\n"));
            if held != wanted {
                return Err(format!(
                    "{MEMORY_COPY} holds {held:?}, the model {wanted:?}"
                ));
            }
        }
        let (shared, _) = self.share(PROJECT)?;
        let wanted = model.share();
        if shared != wanted {
            return Err(format!(
                "a share to the item's project did {shared:?}, the model {wanted:?}"
            ));
        }
        let (shared, sources) = self.share(OTHER)?;
        let none = Shared::Sent {
            named: false,
            notes: Vec::new(),
        };
        if shared != none || !sources.is_empty() {
            return Err(format!(
                "a share to the other project did {shared:?}, naming {sources:?}"
            ));
        }
        Ok(())
    }
}

#[cfg(unix)]
fn set_executable(path: &Path, executable: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if executable { 0o755 } else { 0o644 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(not(unix))]
fn set_executable(_: &Path, _: bool) {}

/// Every file below `folder`.
fn walk(folder: &Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(walk(&path));
        } else {
            found.push(path);
        }
    }
    found
}

/// What is at `path`, for a failure message.
fn describe(path: &Path) -> Vec<(String, String)> {
    if path.is_file() {
        return vec![(String::new(), fs::read_to_string(path).unwrap_or_default())];
    }
    walk(path)
        .into_iter()
        .map(|file| {
            (
                file.strip_prefix(path)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                fs::read_to_string(&file).unwrap_or_default(),
            )
        })
        .collect()
}

/// Copies the folder `from` to `to`, as `cp -R` does.
fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_folder(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// Runs `ops` from a fresh checkout linked to the item's project, checking
/// the model after each one.
fn run(service: &Service, config: Config, ops: &[Op]) -> Result<(), String> {
    service.reset(config);
    let home = Home::new();
    home.sign_in(&service.server.origin, json!({"write":true}));
    for project in [PROJECT, OTHER] {
        home.approve_fixture_script(
            &service.server.origin,
            project,
            SKILL,
            "scripts/check.sh",
            &digest(b"exit 0\n"),
            true,
        );
    }
    let world = World {
        service,
        home,
        checkout: Checkout::new("app", Some("https://github.com/org/app.git")),
        config,
    };
    let linked = world.home.run(world.root(), &["link"]);
    if linked.code != 0 {
        return Err(format!(
            "link exited with {}: {}",
            linked.code, linked.stderr
        ));
    }
    let mut model = Model::new(config);
    if let Some(text) = model.place {
        world.put(text);
    }
    for (step, op) in ops.iter().enumerate() {
        let failed = |error: String| format!("after {:?}: {error}", &ops[..=step]);
        world.act(*op, &model).map_err(failed)?;
        model.apply(*op);
        world.check(&model).map_err(failed)?;
    }
    Ok(())
}

/// Every sequence of `length` operations that each change something.
fn every(config: Config, length: usize) -> Vec<Vec<Op>> {
    let mut found = Vec::new();
    let mut next = vec![(Model::new(config), Vec::new())];
    for _ in 0..length {
        next = next
            .into_iter()
            .flat_map(|(model, ops): (Model, Vec<Op>)| {
                OPS.iter()
                    .filter(|op| model.changes(**op))
                    .map(|op| {
                        let mut model = model.clone();
                        model.apply(*op);
                        let mut ops = ops.clone();
                        ops.push(*op);
                        (model, ops)
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
    }
    found.extend(next.into_iter().map(|(_, ops)| ops));
    found
}

/// A small seeded generator, so a sample can be run again.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % bound as u64).unwrap()
    }
}

/// `count` sequences of `lengths` operations that each change something,
/// for configurations in turn.
fn sample(
    seed: u64,
    count: usize,
    lengths: std::ops::RangeInclusive<usize>,
) -> Vec<(Config, Vec<Op>)> {
    let mut random = Random(seed.max(1));
    let configs = Config::all();
    (0..count)
        .map(|index| {
            let config = configs[index % configs.len()];
            let length = lengths.start() + random.below(lengths.end() - lengths.start() + 1);
            let mut model = Model::new(config);
            let mut ops = Vec::new();
            while ops.len() < length {
                let op = OPS[random.below(OPS.len())];
                if model.changes(op) {
                    model.apply(op);
                    ops.push(op);
                }
            }
            (config, ops)
        })
        .collect()
}

/// Runs `jobs` on as many threads as the machine has, and returns the
/// failures.
fn run_all(jobs: Vec<(Config, Vec<Op>)>) -> Vec<String> {
    let jobs = Arc::new(Mutex::new(jobs));
    let failures = Arc::new(Mutex::new(Vec::new()));
    let workers = thread::available_parallelism().map_or(4, |count| count.get());
    let threads: Vec<_> = (0..workers)
        .map(|_| {
            let (jobs, failures) = (jobs.clone(), failures.clone());
            thread::spawn(move || {
                let service = Service::start();
                loop {
                    let Some((config, ops)) = jobs.lock().unwrap().pop() else {
                        break;
                    };
                    let outcome = catch_unwind(AssertUnwindSafe(|| run(&service, config, &ops)))
                        .unwrap_or_else(|_| Err(format!("panicked running {ops:?}")));
                    if let Err(error) = outcome {
                        failures
                            .lock()
                            .unwrap()
                            .push(format!("{config:?}: {error}"));
                    }
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    let mut failures = failures.lock().unwrap().clone();
    failures.sort();
    failures
}

#[test]
fn shares_follow_the_table_after_every_sequence() {
    let all = std::env::var("THENCEE_SEQUENCES").is_ok_and(|value| value == "all");
    let seed = std::env::var("THENCEE_SEQUENCES_SEED")
        .ok()
        .and_then(|seed| seed.parse().ok())
        .unwrap_or(20_261_210);
    let (length, count, lengths) = if all { (3, 500, 4..=6) } else { (2, 40, 3..=6) };
    let count = std::env::var("THENCEE_SEQUENCES_SAMPLE")
        .ok()
        .and_then(|count| count.parse().ok())
        .unwrap_or(count);
    let mut jobs = Vec::new();
    for config in Config::all() {
        jobs.extend(every(config, length).into_iter().map(|ops| (config, ops)));
    }
    let every_count = jobs.len();
    jobs.extend(sample(seed, count, lengths));
    let total = jobs.len();
    let failures = run_all(jobs);
    eprintln!(
        "{every_count} sequences of {length} operations, and every shorter one, and {count} sampled with seed {seed}: {total} runs, {} failed",
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "{} of {total} sequences failed (seed {seed}):\n{}",
        failures.len(),
        failures
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
