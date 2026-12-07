//! Keep settings, destinations and scratch space separate before either transaction implementation runs.
//! Match missing suffixes relative to known directory identities too (two drive letters may name one volume).

use super::*;
use crate::source::SourceKind;
use crate::state::DiskId;
use crate::win::fs::{LeafDirectory, check_leaf_path, same_win_name};

struct Location {
    path: PathBuf,
    role: Role,
    /// The destination whose folder this is. Settings and Copilot's folders are Copilot's.
    owner: String,
    addresses: Vec<(DiskId, PathBuf)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Home,
    Destination(SourceKind),
    SkillWork,
    LeafWork,
    /// A folder some destination's record still names (set aside, with its pending marker and backups). Held for that
    /// destination: nobody else may take it over.
    Recorded,
}

pub(super) struct Roots {
    locations: Vec<Location>,
    pins: HashMap<PathBuf, (LeafDirectory, DiskId)>,
    /// Each destination's name, for the sentences that say which folder overlaps which.
    names: Vec<(String, String)>,
}

/// The folders a destination other than Copilot receives into, decided from the settings alone.
pub(super) struct Folders {
    pub id: String,
    /// The skills folder, or for a destination with no skills folder a stand-in under TSS_HOME that is never made
    /// and never registered: it only gives the record a name for "no skills folder here".
    pub root: PathBuf,
    pub skills: bool,
    pub files: Vec<(SourceKind, PathBuf)>,
}

/// Every folder `id` can receive into must be usable, or none of it is used.
pub(super) fn resolve(paths: &Paths, cfg: &Config, id: &str) -> Result<Folders, String> {
    let mut f = Folders { id: id.to_owned(), root: PathBuf::new(), skills: true, files: Vec::new() };
    for kind in [SourceKind::Skills, SourceKind::Agents, SourceKind::Instructions] {
        if !cfg.destinations.supports(id, kind) {
            if kind == SourceKind::Skills {
                f.skills = false;
                f.root = crate::destination::no_skills_stand_in(&paths.home, id);
            }
            continue;
        }
        let folder = paths.destination_root(cfg, id, kind)?;
        if kind == SourceKind::Skills {
            f.root = folder;
        } else {
            f.files.push((kind, folder));
        }
    }
    Ok(f)
}

pub(super) fn cannot_read(path: &Path, e: impl fmt::Display) -> String {
    format!("cannot read {}: {e}", path.display())
}

fn prefix(a: &Path, b: &Path) -> bool {
    let mut parts = b.components();
    a.components().all(|c| parts.next().is_some_and(|p| same_win_name(&c.as_os_str().to_string_lossy(), &p.as_os_str().to_string_lossy())))
}

fn overlap(a: &Path, b: &Path) -> bool {
    prefix(a, b) || prefix(b, a)
}

impl Roots {
    fn new(cfg: &Config) -> Self {
        let names = cfg.destinations.ids().into_iter().filter_map(|id| cfg.destinations.name_of(&id).map(|name| (id, name))).collect();
        Roots { locations: vec![], pins: HashMap::new(), names }
    }

    /// A folder as another folder's problem names it.
    fn label(&self, owner: &str, role: Role) -> String {
        let who = if owner == crate::destination::COPILOT { "Copilot" } else { self.names.iter().find(|(id, _)| id == owner).map_or(owner, |(_, name)| name) };
        match role {
            Role::Home => "the app's settings folder".to_owned(),
            Role::Destination(kind) => format!("the {who} {} folder", crate::destination::kind_word(kind)),
            Role::SkillWork | Role::LeafWork => format!("the {who} work folder"),
            Role::Recorded => format!("a folder {who} still has an unfinished change in"),
        }
    }

    /// A folder as its own problem starts: the type is named, because a window shows it under that type's row.
    fn subject(&self, owner: &str, role: Role) -> String {
        match role {
            Role::Destination(kind) => format!("The {} folder", kind.heading()),
            _ => crate::board::capitalized(&self.label(owner, role)),
        }
    }

    fn add(&mut self, path: PathBuf, role: Role) -> Result<(), String> {
        self.add_for(crate::destination::COPILOT, path, role)
    }

    fn add_for(&mut self, owner: &str, path: PathBuf, role: Role) -> Result<(), String> {
        let subject = self.subject(owner, role);
        let err = |e| format!("{subject} ({}) cannot be checked: {e}", path.display());
        check_leaf_path(&path).map_err(err)?;
        let mut addresses = Vec::new();
        for dir in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            if !self.pins.contains_key(dir) {
                match LeafDirectory::pin(dir, false) {
                    Ok(pin) => {
                        let id = pin.id().map_err(err)?;
                        self.pins.insert(dir.into(), (pin, id));
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound && dir.parent().is_some() => break,
                    Err(e) => return Err(err(e)),
                }
            }
            addresses.push((self.pins[dir].1, path.strip_prefix(dir).unwrap().to_owned()));
        }
        for old in &self.locations {
            // Leaf work is shared ONLY by exact journal-owned names; it is never swept.
            if old.role == role && role == Role::LeafWork && old.path == path && old.owner == owner {
                return Ok(());
            }
            // A destination's own record of where it used to work is not in the way of that destination.
            if (old.role == Role::Recorded || role == Role::Recorded) && old.owner == owner {
                continue;
            }
            if overlap(&old.path, &path) || addresses.iter().any(|(id, p)| old.addresses.iter().any(|(other, q)| id == other && overlap(p, q))) {
                return Err(format!("{subject} overlaps {}.", self.label(&old.owner, old.role)));
            }
        }
        self.locations.push(Location { path, role, owner: owner.to_owned(), addresses });
        Ok(())
    }

    /// Takes every folder of a destination other than Copilot, together or not at all: its skills folder and skills work
    /// folder when it has a skills folder, and for each agents or instructions folder that folder and the leaf work
    /// folder beside it.
    pub(super) fn add_destination(&mut self, dest: &str, skills: Option<(PathBuf, PathBuf)>, files: &[(SourceKind, PathBuf, PathBuf)]) -> Result<(), String> {
        let before = self.locations.len();
        let mut result = Ok(());
        if let Some((root, work)) = skills {
            result = self.add_for(dest, root, Role::Destination(SourceKind::Skills)).and_then(|()| self.add_for(dest, work, Role::SkillWork));
        }
        for (kind, root, work) in files {
            if result.is_err() {
                break;
            }
            result = self.add_for(dest, root.clone(), Role::Destination(*kind)).and_then(|()| self.add_for(dest, work.clone(), Role::LeafWork));
        }
        if result.is_err() {
            self.locations.truncate(before);
        }
        result
    }

    /// Gives up the folders of a destination that turned out to be unusable. What its record still names stays held.
    pub(super) fn release(&mut self, dest: &str) {
        self.locations.retain(|l| l.owner != dest || l.role == Role::Recorded);
    }

    /// Holds a folder a destination's record still names, so no other destination can be pointed at it. Fails when a
    /// destination that is already placed there.
    pub(super) fn reserve_recorded(&mut self, dest: &str, dir: &Path) -> Result<(), String> {
        self.add_for(dest, dir.to_path_buf(), Role::Recorded)
    }

    /// A folder that still holds an interrupted change of `owner` stays its: nobody else may be set up there until it
    /// is finished.
    pub(super) fn claim_unfinished(&mut self, owner: &str, state: &State) {
        for aside in state.set_aside.iter().filter(|a| a.repos.values().any(|r| r.has_pending())) {
            let dir = Path::new(&aside.skills_dir);
            let _ = self.reserve_recorded(owner, dir);
            let _ = self.reserve_recorded(owner, &crate::destination::skill_work_dir(dir, owner));
        }
    }

    /// Takes the folders of a destination other than Copilot and checks its records against them. All or nothing.
    pub(super) fn place(&mut self, f: &Folders, state: &State, cfg: &Config) -> Result<(), String> {
        use crate::destination::{leaf_work_dir, skill_work_dir};
        let skills = f.skills.then(|| (f.root.clone(), skill_work_dir(&f.root, &f.id)));
        let files: Vec<_> = f.files.iter().map(|(kind, root)| (*kind, root.clone(), leaf_work_dir(root, &f.id))).collect();
        self.add_destination(&f.id, skills, &files)?;
        let checked = self.validate_state(&f.id, state, cfg);
        if checked.is_err() {
            self.release(&f.id);
        }
        checked
    }

    /// The folder a destination's skills go in.
    pub(super) fn path_of(&self, dest: &str, kind: SourceKind) -> Result<&Path, String> {
        self.locations
            .iter()
            .find(|p| p.role == Role::Destination(kind) && p.owner == dest)
            .map(|l| l.path.as_path())
            .ok_or_else(|| format!("no destination for {kind:?}"))
    }

    /// Checks the records of `dest` against where its folders are now. Copilot's are checked for every lane; another
    /// destination's only for the lanes it receives (a lane that is off there keeps its records as they are).
    pub(super) fn validate_state(&self, dest: &str, state: &State, cfg: &Config) -> Result<(), String> {
        let copilot = dest == crate::destination::COPILOT;
        for s in cfg.repos() {
            if s.kind == SourceKind::Plugins {
                if copilot {
                    state.check_plugin_id(&s.id)?;
                }
                continue;
            }
            if !copilot && !(s.kind != SourceKind::Skills && cfg.delivers(&s.source, dest, s.kind)) {
                continue;
            }
            // Let pending work settle at its persisted destination before today's settings can
            // reject or redirect the source that originally created the transaction.
            if state.loose_sources().get(&s.id).is_some_and(|r| r.binding().kind() == s.kind && r.leaves().iter().any(|leaf| leaf.interrupted())) {
                continue;
            }
            if let Some(binding) = state.binding_for(s)? {
                let root = self.path_of(dest, s.kind)?;
                if !same_win_name(&root.to_string_lossy(), &binding.root().to_string_lossy()) {
                    return Err(format!(
                        "The {} folder is not the one that holds the files already delivered from source '{}'. Choose the folder they are in: {}",
                        s.kind.heading(),
                        s.id,
                        binding.root().display()
                    ));
                }
            }
        }
        for (id, r) in state.loose_sources() {
            for loc in &self.locations {
                let own = loc.owner == dest && (loc.role == Role::Destination(r.binding().kind()) || loc.role == Role::Recorded);
                if !own && (overlap(r.binding().root(), &loc.path) || loc.addresses.iter().any(|(id, _)| Some(*id) == r.directory_id)) {
                    return Err(format!(
                        "Files already delivered from source '{id}' overlap {} (they are in {})",
                        self.label(&loc.owner, loc.role),
                        r.binding().root().display()
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn path(&self, kind: SourceKind) -> Result<&Path, String> {
        self.path_of(crate::destination::COPILOT, kind)
    }
}

pub(super) fn check(paths: &Paths, cfg: &Config, draft: Option<SourceKind>) -> Result<Roots, String> {
    let mut roots = Roots::new(cfg);
    roots.add(paths.home.clone(), Role::Home)?;
    roots.add(paths.root(SourceKind::Skills)?, Role::Destination(SourceKind::Skills))?;
    roots.add(paths.work_dir(), Role::SkillWork)?;
    for kind in [SourceKind::Agents, SourceKind::Instructions] {
        let required = paths.has_file_root(kind) || draft == Some(kind) || cfg.repos().iter().any(|r| r.kind == kind);
        let dir = match paths.root(kind) {
            Ok(dir) => dir,
            Err(_) if !required => continue, // isolated skills-only copy: never infer a real profile root
            Err(e) => return Err(e),
        };
        let work = dir.parent().ok_or("the file destination needs a parent for staging")?.join(crate::apply::leaf::WORK);
        roots.add(dir, Role::Destination(kind))?;
        roots.add(work, Role::LeafWork)?;
    }
    Ok(roots)
}

struct Judged {
    /// The folders of every destination other than Copilot whose folders could be decided.
    folders: Vec<Folders>,
    problems: Vec<(String, String)>,
}

/// Places every destination's folders the way a check does and collects why some cannot be. Copilot is placed first,
/// then the destinations in use in the order of the settings, so a clash is the later one's. Without `last` a
/// destination nobody uses is placed alone, after those, and never gets in their way. With `last`, every other
/// destination is placed first and that one is placed after all of them, so a clash is always its.
fn judge(paths: &Paths, cfg: &Config, last: Option<&str>) -> Judged {
    use crate::destination::COPILOT;
    let mut out = Judged { folders: Vec::new(), problems: Vec::new() };
    let read = |path: &Path| -> Result<State, String> {
        let mut state = State::load_sources_with(path, false).map_err(|e| cannot_read(path, e))?.state;
        state.sanitize();
        Ok(state)
    };
    let mut roots = match check(paths, cfg, None) {
        Ok(roots) => roots,
        Err(why) => {
            out.problems.push((COPILOT.to_owned(), why));
            Roots::new(cfg)
        }
    };
    let primary = read(&paths.state_file());
    match &primary {
        Ok(state) if out.problems.is_empty() => out.problems.extend(roots.validate_state(COPILOT, state, cfg).err().map(|why| (COPILOT.to_owned(), why))),
        Ok(_) => {}
        Err(why) => out.problems.push((COPILOT.to_owned(), why.clone())),
    }
    let mut loaded = Vec::new();
    for id in cfg.destinations.ids().into_iter().filter(|d| d != COPILOT) {
        let path = paths.state_file_for(&id);
        let used = cfg.repos().iter().any(|r| r.kind != SourceKind::Plugins && cfg.delivers(&r.source, &id, r.kind)) || stamp_of(&path) != Some(Stamp(None));
        let found = resolve(paths, cfg, &id).and_then(|f| {
            let mut state = read(&path)?;
            let _ = state.follow_folder(&f.root.display().to_string());
            Ok((f, state))
        });
        match found {
            Ok((f, state)) => loaded.push((f, state, used)),
            Err(why) => out.problems.push((id, why)),
        }
    }
    if let Ok(state) = &primary {
        roots.claim_unfinished(COPILOT, state);
    }
    for (f, state, _) in &loaded {
        roots.claim_unfinished(&f.id, state);
    }
    loaded.sort_by_key(|(f, _, used)| (last == Some(f.id.as_str()), !used));
    for (f, state, used) in loaded {
        match roots.place(&f, &state, cfg) {
            Ok(()) if !used && last.is_none() => roots.release(&f.id),
            Ok(()) => {}
            Err(why) => out.problems.push((f.id.clone(), why)),
        }
        out.folders.push(f);
    }
    out
}

/// What Settings shows for each destination: the folder it will use for each type it takes and, when it cannot be
/// used, why, in the words a check gives. It reads the disk, so call it where a check would run, not on every paint.
pub fn destination_list(paths: &Paths, cfg: &Config) -> Vec<crate::destination::DestinationInfo> {
    let judged = judge(paths, cfg, None);
    let mut list = cfg.destination_list();
    for d in &mut list {
        d.problem = judged.problems.iter().find(|(id, _)| *id == d.id).map(|(_, why)| why.clone());
        for t in d.types.iter_mut().filter(|t| t.supported && t.kind != SourceKind::Plugins) {
            let found = if d.id == crate::destination::COPILOT {
                paths.root(t.kind).ok()
            } else {
                judged.folders.iter().find(|f| f.id == d.id).and_then(|f| match t.kind {
                    SourceKind::Skills => f.skills.then(|| f.root.clone()),
                    kind => f.files.iter().find(|(k, _)| *k == kind).map(|(_, p)| p.clone()),
                })
            };
            // A custom destination shows the text its owner typed; a built-in one, the folder it resolves to.
            if t.folder.is_none() {
                t.folder = found.map(|p| p.display().to_string());
            }
        }
    }
    list
}

/// Refuses a change of the settings that gives `dest` a problem it did not have. The destination is judged as if it
/// were set up after every other one, in use or not, so a folder that clashes with a destination that is switched off
/// today is refused now, not on the day that one is turned on. A problem the destination already had does not block an
/// unrelated edit, and fixing one is always allowed.
pub fn check_destination_change(paths: &Paths, before: &Config, after: &Config, dest: &str) -> Result<(), String> {
    let problem = |cfg: &Config| judge(paths, cfg, Some(dest)).problems.into_iter().find(|(id, _)| id == dest).map(|(_, why)| why);
    match problem(after) {
        Some(why) if problem(before).as_ref() != Some(&why) => Err(why),
        _ => Ok(()),
    }
}
