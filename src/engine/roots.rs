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
}

fn prefix(a: &Path, b: &Path) -> bool {
    let mut parts = b.components();
    a.components().all(|c| parts.next().is_some_and(|p| same_win_name(&c.as_os_str().to_string_lossy(), &p.as_os_str().to_string_lossy())))
}

fn overlap(a: &Path, b: &Path) -> bool {
    prefix(a, b) || prefix(b, a)
}

impl Roots {
    fn add(&mut self, path: PathBuf, role: Role) -> Result<(), String> {
        self.add_for(crate::destination::COPILOT, path, role)
    }

    fn add_for(&mut self, owner: &str, path: PathBuf, role: Role) -> Result<(), String> {
        let err = |e| format!("cannot validate {}: {e}", path.display());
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
                return Err(format!("folders must not overlap: {} and {}", old.path.display(), path.display()));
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
                    return Err(format!("source '{}' is bound to another destination root", s.id));
                }
            }
        }
        for r in state.loose_sources().values() {
            for loc in &self.locations {
                let own = loc.owner == dest && (loc.role == Role::Destination(r.binding().kind()) || loc.role == Role::Recorded);
                if !own && (overlap(r.binding().root(), &loc.path) || loc.addresses.iter().any(|(id, _)| Some(*id) == r.directory_id)) {
                    return Err(format!("{} overlaps a recorded file destination", loc.path.display()));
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
    let mut roots = Roots { locations: vec![], pins: HashMap::new() };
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
