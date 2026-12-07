//! Where a source's items are delivered besides Copilot. Settings and rules only: nothing here reads the disk, the
//! clock or (except through the `env` argument of the root functions) the environment.
//!
//! A destination is a complete namespace of its own: its roots, its record file (`state-ID.json` in the app folder)
//! and its work folders. Copilot is the one that already exists; its roots, record file and lane IDs are unchanged and
//! its route is the existing type switches. The others are opt-in: nothing is delivered anywhere until the user turns
//! a (destination, type) pair on, in Settings for every source or for one source.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::pathsafe;
use crate::source::SourceKind::{self, Agents, Instructions, Plugins, Skills};

pub const COPILOT: &str = "copilot";
pub const CLAUDE: &str = "claude";
pub const CODEX: &str = "codex";
const CUSTOM: &str = "custom-";
/// The types a destination other than Copilot can receive. Plugins are installed only by Copilot CLI.
pub const ROUTED: [SourceKind; 3] = [Skills, Agents, Instructions];
const MAX_NAME: usize = 60;
const MAX_CUSTOM_NUMBER: u32 = 999_999;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DestKind {
    Copilot,
    Claude,
    Codex,
    Custom,
}

impl DestKind {
    pub fn of(id: &str) -> Option<DestKind> {
        match id {
            COPILOT => Some(DestKind::Copilot),
            CLAUDE => Some(DestKind::Claude),
            CODEX => Some(DestKind::Codex),
            _ if custom_number(id).is_some() => Some(DestKind::Custom),
            _ => None,
        }
    }
}

/// `custom-N`, N from 1 to 999999 without leading zeros.
fn custom_number(id: &str) -> Option<u32> {
    let digits = id.strip_prefix(CUSTOM)?;
    let ok = !digits.is_empty() && digits.len() <= 6 && !digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit());
    ok.then(|| digits.parse().ok()).flatten()
}

pub fn builtin_name(id: &str) -> Option<&'static str> {
    match id {
        COPILOT => Some("Copilot"),
        CLAUDE => Some("Claude Code"),
        CODEX => Some("Codex"),
        _ => None,
    }
}

/// The fixed table of what the built-in destinations can receive. A custom destination receives whatever type has a
/// folder (see [`CustomDestination::folder`]).
pub fn builtin_supports(id: &str, kind: SourceKind) -> bool {
    match id {
        COPILOT => true,
        CLAUDE | CODEX => kind == Skills,
        _ => false,
    }
}

/// The record file of one destination in the app folder. Copilot's is the file that has always been there.
pub fn state_file_name(dest: &str) -> String {
    if dest == COPILOT { "state.json".into() } else { format!("state-{dest}.json") }
}

/// The work folder for skills, beside the skills root. Never shared: another destination's name is never swept.
pub fn skill_work_name(dest: &str) -> String {
    if dest == COPILOT { ".tss-work".into() } else { format!(".tss-work-{dest}") }
}

/// The work folder for agent and instruction files, beside their root.
pub fn leaf_work_name(dest: &str) -> String {
    if dest == COPILOT { crate::apply::leaf::WORK.into() } else { format!("{}-{dest}", crate::apply::leaf::WORK) }
}

/// Scratch space for one destination's skills root: beside the root (same volume, so renames are atomic), under a
/// name that belongs to this destination alone, so nothing here is ever another destination's stage.
pub fn skill_work_dir(root: &Path, dest: &str) -> PathBuf {
    beside(root, &skill_work_name(dest))
}

pub fn leaf_work_dir(root: &Path, dest: &str) -> PathBuf {
    beside(root, &leaf_work_name(dest))
}

/// Where the record of a destination without a skills folder says its skills folder is. Nothing is ever made there; it
/// only lets the record say "no skills folder", and it lies in the app's own folder so no real folder is ever named.
pub fn no_skills_stand_in(home: &Path, dest: &str) -> PathBuf {
    home.join(format!("{dest}-no-skills"))
}

fn beside(root: &Path, name: &str) -> PathBuf {
    match root.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.join(name),
        _ => root.join(name),
    }
}

fn is_none<T>(v: &Option<T>) -> bool {
    v.is_none()
}

/// A choice per type. `None` means the choice is not made here: a source follows Settings, and Settings follow the
/// built-in default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Routes {
    #[serde(skip_serializing_if = "is_none")]
    pub skills: Option<bool>,
    #[serde(skip_serializing_if = "is_none")]
    pub agents: Option<bool>,
    #[serde(skip_serializing_if = "is_none")]
    pub instructions: Option<bool>,
}

impl Routes {
    pub fn get(&self, kind: SourceKind) -> Option<bool> {
        match kind {
            Skills => self.skills,
            Agents => self.agents,
            Instructions => self.instructions,
            Plugins => None,
        }
    }

    pub fn set(&mut self, kind: SourceKind, value: Option<bool>) -> Result<(), String> {
        match kind {
            Skills => self.skills = value,
            Agents => self.agents = value,
            Instructions => self.instructions = value,
            Plugins => return Err("Plugins are only installed through Copilot CLI".into()),
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        *self == Routes::default()
    }
}

/// The folders of a custom destination on this machine. A type is delivered only when its folder is set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Folders {
    #[serde(skip_serializing_if = "is_none")]
    pub skills: Option<String>,
    #[serde(skip_serializing_if = "is_none")]
    pub agents: Option<String>,
    #[serde(skip_serializing_if = "is_none")]
    pub instructions: Option<String>,
}

impl Folders {
    pub fn get(&self, kind: SourceKind) -> Option<&str> {
        match kind {
            Skills => self.skills.as_deref(),
            Agents => self.agents.as_deref(),
            Instructions => self.instructions.as_deref(),
            Plugins => None,
        }
    }

    fn slot(&mut self, kind: SourceKind) -> Option<&mut Option<String>> {
        match kind {
            Skills => Some(&mut self.skills),
            Agents => Some(&mut self.agents),
            Instructions => Some(&mut self.instructions),
            Plugins => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomDestination {
    /// `custom-N`. Never changes and is never given to another destination.
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "folders_empty")]
    pub folders: Folders,
}

fn folders_empty(f: &Folders) -> bool {
    *f == Folders::default()
}

impl CustomDestination {
    pub fn folder(&self, kind: SourceKind) -> Option<&str> {
        self.folders.get(kind)
    }
}

/// The destination settings of this machine. Never exported to the portable companions: the folders belong to the
/// machine, and so does the question of which tools are installed on it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DestinationSettings {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub custom: Vec<CustomDestination>,
    /// The default per (destination, type) for every source that does not say otherwise.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub defaults: BTreeMap<String, Routes>,
    /// The number the next custom destination gets, so that a removed destination's ID is never reused.
    #[serde(skip_serializing_if = "is_zero")]
    pub next_custom: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Where the answer to 'does this source go there?' comes from, so that a screen can offer Reset only for a choice
/// made on the source itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteFrom {
    Source,
    Settings,
    BuiltIn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    pub on: bool,
    pub from: RouteFrom,
}

/// One destination as a screen shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationInfo {
    pub id: String,
    pub name: String,
    pub kind: DestKind,
    pub types: Vec<TypeInfo>,
    /// Why this destination cannot be used right now, as a sentence that starts with a word and names the folder it is
    /// about ("The Agents folder overlaps the Copilot agents folder."). Only [`crate::engine::destination_list`] knows
    /// (it looks at the disk); [`Config::destination_list`] leaves it empty.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeInfo {
    pub kind: SourceKind,
    /// The destination can receive this type (a custom destination: it has a folder for it).
    pub supported: bool,
    /// The folder the destination uses for this type. A custom destination's is the text its owner typed. A built-in
    /// destination's is filled in only by [`crate::engine::destination_list`], which resolves it the way the engine does.
    pub folder: Option<String>,
    /// What a source follows when it says nothing.
    pub default: Route,
}

impl DestinationSettings {
    pub fn is_default(&self) -> bool {
        *self == DestinationSettings::default()
    }

    pub fn custom(&self, id: &str) -> Option<&CustomDestination> {
        self.custom.iter().find(|c| c.id == id)
    }

    /// Every destination ID this machine knows, Copilot first.
    pub fn ids(&self) -> Vec<String> {
        [COPILOT, CLAUDE, CODEX].into_iter().map(str::to_owned).chain(self.custom.iter().map(|c| c.id.clone())).collect()
    }

    pub fn name_of(&self, id: &str) -> Option<String> {
        builtin_name(id).map(str::to_owned).or_else(|| self.custom(id).map(|c| c.name.clone()))
    }

    pub fn supports(&self, dest: &str, kind: SourceKind) -> bool {
        match DestKind::of(dest) {
            Some(DestKind::Custom) => self.custom(dest).and_then(|c| c.folder(kind)).is_some(),
            Some(_) => builtin_supports(dest, kind),
            None => false,
        }
    }

    /// What every source follows for one (destination, type) when it says nothing.
    pub fn default_for(&self, dest: &str, kind: SourceKind) -> Route {
        match self.defaults.get(dest).and_then(|r| r.get(kind)) {
            Some(on) if dest != COPILOT => Route { on, from: RouteFrom::Settings },
            _ => Route { on: dest == COPILOT && builtin_supports(dest, kind), from: RouteFrom::BuiltIn },
        }
    }

    /// The route for one source: its own choice, else the Settings default, else the built-in default. A destination
    /// that does not exist, or cannot receive the type, is off.
    pub fn route(&self, source: &BTreeMap<String, Routes>, dest: &str, kind: SourceKind) -> Route {
        if dest == COPILOT || !self.supports(dest, kind) {
            return Route { on: dest == COPILOT && builtin_supports(dest, kind), from: RouteFrom::BuiltIn };
        }
        match source.get(dest).and_then(|r| r.get(kind)) {
            Some(on) => Route { on, from: RouteFrom::Source },
            None => self.default_for(dest, kind),
        }
    }

    pub fn list(&self) -> Vec<DestinationInfo> {
        self.ids()
            .into_iter()
            .map(|id| {
                let kind = DestKind::of(&id).expect("listed IDs are valid");
                let types = [Skills, Agents, Instructions, Plugins]
                    .into_iter()
                    .map(|k| TypeInfo {
                        kind: k,
                        supported: if kind == DestKind::Custom { self.supports(&id, k) } else { builtin_supports(&id, k) },
                        folder: self.custom(&id).and_then(|c| c.folder(k)).map(str::to_owned),
                        default: self.default_for(&id, k),
                    })
                    .collect();
                DestinationInfo { name: self.name_of(&id).unwrap_or_default(), id, kind, types, problem: None }
            })
            .collect()
    }

    /// Everything a hand-edited file could get wrong.
    pub fn validate(&self) -> Result<(), String> {
        let mut ids = std::collections::HashSet::new();
        let mut names: std::collections::HashSet<String> = [COPILOT, CLAUDE, CODEX].iter().filter_map(|id| builtin_name(id)).map(pathsafe::fold).collect();
        for c in &self.custom {
            if custom_number(&c.id).is_none() {
                return Err(format!("'{}' is not a destination ID (custom destinations are custom-1, custom-2, ...)", pathsafe::printable(&c.id)));
            }
            if !ids.insert(c.id.clone()) {
                return Err(format!("two destinations share the ID '{}'", c.id));
            }
            check_name(&c.name)?;
            if !names.insert(pathsafe::fold(&c.name)) {
                return Err(format!("another destination is already called '{}'", pathsafe::printable(&c.name)));
            }
            for kind in ROUTED {
                if let Some(folder) = c.folder(kind) {
                    check_folder(folder).map_err(|why| format!("{}: the {} folder {why}", c.id, kind_word(kind)))?;
                }
            }
        }
        let highest = self.custom.iter().filter_map(|c| custom_number(&c.id)).max().unwrap_or(0);
        if self.next_custom != 0 && self.next_custom <= highest {
            return Err(format!("the next destination number {} is not above the existing custom-{highest}", self.next_custom));
        }
        for (dest, routes) in &self.defaults {
            check_routes(dest, routes)?;
        }
        Ok(())
    }

    /// What a portable export carries: the choices for the built-in destinations. A custom destination's name and
    /// folders belong to this machine, and so does what its ID means.
    pub fn exportable(&self) -> DestinationSettings {
        let defaults = self
            .defaults
            .iter()
            .filter(|(dest, _)| matches!(DestKind::of(dest), Some(DestKind::Claude | DestKind::Codex)))
            .map(|(d, r)| (d.clone(), *r))
            .collect();
        DestinationSettings { defaults, ..DestinationSettings::default() }
    }

    fn next_number(&self) -> Result<u32, String> {
        let highest = self.custom.iter().filter_map(|c| custom_number(&c.id)).max().unwrap_or(0);
        let next = self.next_custom.max(highest + 1).max(1);
        if next > MAX_CUSTOM_NUMBER {
            return Err("too many destinations have been created".into());
        }
        Ok(next)
    }
}

/// A choice in a file must be one the fixed table allows. Destination IDs this app does not know are ignored, so a
/// file that has more destinations than this machine (or a newer app) still loads.
fn check_routes(dest: &str, routes: &Routes) -> Result<(), String> {
    match DestKind::of(dest) {
        Some(DestKind::Copilot) => Err("Copilot has no destination choices: its types follow the type switches".into()),
        Some(DestKind::Claude | DestKind::Codex) if routes.agents.is_some() || routes.instructions.is_some() => {
            Err(format!("{} only takes skills", builtin_name(dest).unwrap_or(dest)))
        }
        _ => Ok(()),
    }
}

pub(crate) fn kind_word(kind: SourceKind) -> &'static str {
    match kind {
        Skills => "skills",
        Agents => "agents",
        Instructions => "instructions",
        Plugins => "plugins",
    }
}

/// A person's name for a destination: one line, not empty, and different from every other destination's.
pub fn check_name(name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("give the destination a name".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("the name can be at most {MAX_NAME} characters"));
    }
    if pathsafe::printable(name) != name {
        return Err("the name cannot hold control or direction characters".into());
    }
    Ok(())
}

/// The syntax of a folder a person chose: a full drive or network share path, no `..`, names Windows accepts.
pub fn check_folder(folder: &str) -> Result<(), String> {
    let text = folder.trim();
    if text.is_empty() {
        return Err("is empty".into());
    }
    crate::source::check_root(Path::new(text)).map_err(|why| format!("is not usable: {why}"))
}

/// The real profile folders no copy with its own test home may ever use.
fn protected_profile_folders(profile: &Path) -> [PathBuf; 3] {
    [".copilot", ".claude", ".agents"].map(|d| profile.join(d))
}

fn overlaps(a: &Path, b: &Path) -> bool {
    let (a, b) = (pathsafe::fold(&a.to_string_lossy()), pathsafe::fold(&b.to_string_lossy()));
    let (a, b) = (a.trim_end_matches('\\'), b.trim_end_matches('\\'));
    let inside = |inner: &str, outer: &str| inner == outer || inner.strip_prefix(outer).is_some_and(|rest| rest.starts_with('\\'));
    inside(a, b) || inside(b, a)
}

/// When a copy is isolated (tests, scripts), a destination folder must be one it was told about, outside every real
/// assistant profile folder.
fn check_isolated(path: &Path, env: &dyn Fn(&str) -> Option<OsString>, subject: &str) -> Result<(), String> {
    let profile = env("USERPROFILE").map(PathBuf::from).filter(|p| crate::source::check_root(p).is_ok());
    let profile = profile.ok_or_else(|| format!("{subject} cannot be checked against the assistant profiles: USERPROFILE is missing or is not a full path"))?;
    if protected_profile_folders(&profile).iter().any(|p| overlaps(p, path)) {
        return Err(format!("{subject} must name an isolated folder outside the Copilot, Claude and Codex profile folders"));
    }
    Ok(())
}

/// The skills folder of Claude Code (`~\.claude\skills`) or Codex (`~\.agents\skills`). `TSS_CLAUDE_SKILLS_DIR` and
/// `TSS_CODEX_SKILLS_DIR` replace them. In an isolated copy the variable is required and the real profile is never
/// consulted: a missing one is an error, not a guess.
pub(crate) fn builtin_root(dest: &str, env: &dyn Fn(&str) -> Option<OsString>) -> Result<PathBuf, String> {
    let (key, folder) = match dest {
        CLAUDE => ("TSS_CLAUDE_SKILLS_DIR", [".claude", "skills"]),
        CODEX => ("TSS_CODEX_SKILLS_DIR", [".agents", "skills"]),
        _ => return Err(format!("'{dest}' has no built-in folder")),
    };
    let isolated = crate::source::is_isolated(env);
    let subject = format!("The Skills folder ({key})");
    let path = match (env(key), isolated) {
        (Some(p), _) => PathBuf::from(p),
        (None, true) => return Err(format!("The Skills folder is not set: set {key} to an isolated folder for this copy")),
        (None, false) => {
            let profile = env("USERPROFILE").map(PathBuf::from).ok_or("USERPROFILE is not set")?;
            profile.join(folder[0]).join(folder[1])
        }
    };
    crate::source::check_root(&path).map_err(|why| format!("{subject} is not usable: {why}"))?;
    if isolated {
        check_isolated(&path, env, &subject)?;
    }
    Ok(path)
}

/// The folder a person chose for a custom destination's `kind`, checked the same way. A refusal names the type.
pub(crate) fn custom_root(kind: SourceKind, folder: &str, env: &dyn Fn(&str) -> Option<OsString>) -> Result<PathBuf, String> {
    let subject = format!("The {} folder", kind.heading());
    check_folder(folder).map_err(|why| format!("{subject} {why}"))?;
    let path = PathBuf::from(folder.trim());
    if crate::source::is_isolated(env) {
        check_isolated(&path, env, &subject)?;
    }
    Ok(path)
}

impl Config {
    /// The route for one source: whether `dest` also receives this source's `kind`. The type switch of the source is a
    /// separate, earlier question (`SourceConfig::effective_types`); see [`Config::delivers`] for both.
    pub fn route(&self, source: &str, dest: &str, kind: SourceKind) -> Route {
        static NONE: BTreeMap<String, Routes> = BTreeMap::new();
        let routes = self.find_source(source).map_or(&NONE, |s| &s.destinations);
        self.destinations.route(routes, dest, kind)
    }

    /// Whether the items of `kind` from this source are delivered to `dest`. Copilot's answer is the type switch.
    pub fn delivers(&self, source: &str, dest: &str, kind: SourceKind) -> bool {
        let Some(s) = self.find_source(source) else { return false };
        s.effective_types(self.global()).enabled(kind) && self.route(source, dest, kind).on
    }

    /// The destinations other than Copilot that receive `kind` from this source, in a fixed order (Claude Code,
    /// Codex, then the custom ones as listed).
    pub fn extra_destinations(&self, source: &str, kind: SourceKind) -> Vec<String> {
        self.destinations.ids().into_iter().filter(|d| d != COPILOT && self.delivers(source, d, kind)).collect()
    }

    pub fn destination_list(&self) -> Vec<DestinationInfo> {
        self.destinations.list()
    }

    /// The destination settings and every source's own choices, as one check for a loaded or about-to-be-saved file.
    pub(crate) fn check_destinations(&self) -> Result<(), String> {
        self.destinations.validate()?;
        for source in self.sources() {
            for (dest, routes) in &source.destinations {
                check_routes(dest, routes).map_err(|why| format!("{}: {why}", source.id))?;
            }
        }
        Ok(())
    }

    /// Whether anything needs the newer file format: only then is it written, so an upgrade changes no file.
    pub(crate) fn uses_destinations(&self) -> bool {
        !self.destinations.is_default() || self.uses_source_routes()
    }

    pub(crate) fn uses_source_routes(&self) -> bool {
        self.sources().iter().any(|s| !s.destinations.is_empty())
    }

    /// Settings choice for every source. `None` goes back to the built-in default.
    pub fn set_destination_default(&mut self, dest: &str, kind: SourceKind, value: Option<bool>) -> Result<(), String> {
        let known = self.destinations.ids().iter().any(|d| d == dest);
        if !known {
            return Err(format!("there is no destination '{}'", pathsafe::printable(dest)));
        }
        if dest == COPILOT {
            return Err("Copilot has no destination default: its types follow the type switches".into());
        }
        if !self.destinations.supports(dest, kind) && value.is_some() {
            return Err(unsupported(&self.destinations, dest, kind));
        }
        let mut next = self.destinations.clone();
        let routes = next.defaults.entry(dest.to_owned()).or_default();
        routes.set(kind, value)?;
        if routes.is_empty() {
            next.defaults.remove(dest);
        }
        self.destinations = next;
        Ok(())
    }

    /// One source's own choice for one (destination, type). `None` follows Settings again (Reset).
    pub fn set_source_route(&mut self, source: &str, dest: &str, kind: SourceKind, value: Option<bool>) -> Result<(), String> {
        if !self.destinations.ids().iter().any(|d| d == dest) {
            return Err(format!("there is no destination '{}'", pathsafe::printable(dest)));
        }
        if dest == COPILOT {
            return Err("Copilot follows the type switches; use those".into());
        }
        if value.is_some() && !self.destinations.supports(dest, kind) {
            return Err(unsupported(&self.destinations, dest, kind));
        }
        let id = self.find_source(source).map(|s| s.id.clone()).ok_or_else(|| format!("there is no source '{}'", pathsafe::printable(source)))?;
        let mut result = Ok(());
        self.edit_source(&id, |s| {
            let routes = s.destinations.entry(dest.to_owned()).or_default();
            result = routes.set(kind, value);
            if routes.is_empty() {
                s.destinations.remove(dest);
            }
        });
        result
    }

    /// A new custom destination, off everywhere until the user turns it on. Returns its ID.
    pub fn add_custom_destination(&mut self, name: &str) -> Result<String, String> {
        let name = name.trim();
        check_name(name)?;
        let mut next = self.destinations.clone();
        let number = next.next_number()?;
        let id = format!("{CUSTOM}{number}");
        next.custom.push(CustomDestination { id: id.clone(), name: name.to_owned(), folders: Folders::default() });
        next.next_custom = number + 1;
        next.validate()?;
        self.destinations = next;
        Ok(id)
    }

    pub fn rename_custom_destination(&mut self, id: &str, name: &str) -> Result<(), String> {
        let name = name.trim();
        let mut next = self.destinations.clone();
        next.custom.iter_mut().find(|c| c.id == id).ok_or_else(|| format!("there is no custom destination '{}'", pathsafe::printable(id)))?.name =
            name.to_owned();
        next.validate()?;
        self.destinations = next;
        Ok(())
    }

    /// Choose (or clear) the folder a custom destination uses for one type. Whether it overlaps another folder or
    /// holds records for another folder is decided when the app next uses it, before anything is written.
    pub fn set_custom_folder(&mut self, id: &str, kind: SourceKind, folder: Option<&str>) -> Result<(), String> {
        let mut next = self.destinations.clone();
        let dest = next.custom.iter_mut().find(|c| c.id == id).ok_or_else(|| format!("there is no custom destination '{}'", pathsafe::printable(id)))?;
        let slot = dest.folders.slot(kind).ok_or("Plugins are only installed through Copilot CLI")?;
        if let Some(f) = folder {
            check_folder(f).map_err(|why| format!("The {} folder {why}", kind.heading()))?;
        }
        *slot = folder.map(|f| f.trim().to_owned());
        next.validate()?;
        self.destinations = next;
        Ok(())
    }

    /// Removes the destination from the settings, with its defaults and every source's choices for it. What was
    /// delivered stays where it is, and its record file is kept: removing a destination is never a deletion.
    pub fn remove_custom_destination(&mut self, id: &str) -> Result<(), String> {
        if !self.destinations.custom.iter().any(|c| c.id == id) {
            return Err(format!("there is no custom destination '{}'", pathsafe::printable(id)));
        }
        self.destinations.custom.retain(|c| c.id != id);
        self.destinations.defaults.remove(id);
        let sources: Vec<String> = self.sources().iter().filter(|s| s.destinations.contains_key(id)).map(|s| s.id.clone()).collect();
        for source in sources {
            self.edit_source(&source, |s| {
                s.destinations.remove(id);
            });
        }
        Ok(())
    }
}

fn unsupported(settings: &DestinationSettings, dest: &str, kind: SourceKind) -> String {
    let name = settings.name_of(dest).unwrap_or_else(|| dest.to_owned());
    match DestKind::of(dest) {
        Some(DestKind::Custom) => format!("{name} has no folder for {} yet; choose one first", kind_word(kind)),
        _ if kind == Plugins => "Plugins are only installed through Copilot CLI".to_owned(),
        _ => format!("{name} only takes skills"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, RepoConfig};

    fn config() -> Config {
        let mut cfg = Config::default();
        cfg.push_lane(RepoConfig { id: "kit".into(), repo: "o/kit".into(), ..RepoConfig::default() });
        cfg
    }

    #[test]
    fn nothing_is_delivered_beyond_copilot_until_the_user_turns_it_on() {
        let cfg = config();
        assert!(cfg.extra_destinations("kit", Skills).is_empty());
        for dest in [CLAUDE, CODEX] {
            assert_eq!(cfg.route("kit", dest, Skills), Route { on: false, from: RouteFrom::BuiltIn });
        }
        assert_eq!(cfg.route("kit", COPILOT, Skills), Route { on: true, from: RouteFrom::BuiltIn });
        assert!(!cfg.uses_destinations(), "an upgrade must not write the newer format");
    }

    #[test]
    fn a_source_choice_beats_settings_and_reset_goes_back() {
        let mut cfg = config();
        cfg.set_destination_default(CODEX, Skills, Some(true)).unwrap();
        assert_eq!(cfg.route("kit", CODEX, Skills), Route { on: true, from: RouteFrom::Settings });
        cfg.set_source_route("kit", CODEX, Skills, Some(false)).unwrap();
        assert_eq!(cfg.route("kit", CODEX, Skills), Route { on: false, from: RouteFrom::Source });
        assert!(cfg.extra_destinations("kit", Skills).is_empty());
        cfg.set_source_route("kit", CODEX, Skills, None).unwrap();
        assert_eq!(cfg.route("kit", CODEX, Skills), Route { on: true, from: RouteFrom::Settings });
        assert!(cfg.sources()[0].destinations.is_empty(), "a reset leaves no empty entry behind");
        cfg.set_destination_default(CODEX, Skills, None).unwrap();
        assert_eq!(cfg.route("kit", CODEX, Skills).from, RouteFrom::BuiltIn);
        assert!(!cfg.uses_destinations());
    }

    #[test]
    fn a_source_can_opt_in_while_settings_stay_off() {
        let mut cfg = config();
        cfg.set_source_route("kit", CLAUDE, Skills, Some(true)).unwrap();
        assert_eq!(cfg.extra_destinations("kit", Skills), vec![CLAUDE.to_owned()]);
        assert!(cfg.uses_source_routes());
    }

    #[test]
    fn the_type_switch_stays_the_master_switch() {
        let mut cfg = config();
        cfg.set_destination_default(CLAUDE, Skills, Some(true)).unwrap();
        cfg.edit(|sources, _| sources[0].set_type(Skills, Some(false)));
        assert!(cfg.extra_destinations("kit", Skills).is_empty());
    }

    #[test]
    fn built_in_destinations_take_skills_only_and_nobody_takes_plugins() {
        let mut cfg = config();
        for dest in [CLAUDE, CODEX] {
            assert!(cfg.set_destination_default(dest, Agents, Some(true)).unwrap_err().contains("only takes skills"));
            assert!(cfg.set_source_route("kit", dest, Instructions, Some(true)).is_err());
        }
        assert!(cfg.set_destination_default(CLAUDE, Plugins, Some(true)).unwrap_err().contains("Plugins"));
        assert!(cfg.set_destination_default(COPILOT, Skills, Some(false)).is_err());
        assert!(cfg.set_source_route("kit", COPILOT, Skills, Some(false)).is_err());
        assert!(cfg.set_source_route("kit", "nowhere", Skills, Some(true)).is_err());
        assert!(serde_json::from_str::<Routes>(r#"{"plugins":true}"#).is_err());
    }

    #[test]
    fn a_custom_destination_takes_a_type_only_once_it_has_a_folder() {
        let mut cfg = config();
        cfg.edit(|sources, _| sources[0].set_type(Agents, Some(true)));
        let id = cfg.add_custom_destination("  Team share ").unwrap();
        assert_eq!(id, "custom-1");
        assert!(cfg.set_destination_default(&id, Agents, Some(true)).unwrap_err().contains("no folder"));
        cfg.set_custom_folder(&id, Agents, Some(r"D:\share\agents")).unwrap();
        cfg.set_destination_default(&id, Agents, Some(true)).unwrap();
        assert_eq!(cfg.extra_destinations("kit", Agents), vec![id.clone()]);
        assert!(cfg.extra_destinations("kit", Skills).is_empty());
        cfg.set_custom_folder(&id, Agents, None).unwrap();
        assert!(cfg.extra_destinations("kit", Agents).is_empty(), "no folder, nothing delivered");
        assert!(cfg.set_custom_folder(&id, Plugins, Some(r"D:\x")).is_err());
    }

    #[test]
    fn custom_destination_ids_are_never_reused() {
        let mut cfg = config();
        let first = cfg.add_custom_destination("One").unwrap();
        cfg.remove_custom_destination(&first).unwrap();
        assert_eq!(cfg.add_custom_destination("Two").unwrap(), "custom-2");
        let mut clean = cfg.clone();
        clean.remove_custom_destination("custom-2").unwrap();
        assert!(!clean.destinations.is_default(), "the counter remembers what was handed out");
    }

    #[test]
    fn names_and_folders_are_checked() {
        let mut cfg = config();
        for bad in ["", "   ", "Codex", "claude code", "COPILOT", "a\nb", &"x".repeat(61)] {
            assert!(cfg.add_custom_destination(bad).is_err(), "{bad:?}");
        }
        let id = cfg.add_custom_destination("Share").unwrap();
        assert!(cfg.add_custom_destination("SHARE").is_err());
        for bad in ["", "relative", r"D:\a\..\b", r"D:\bad|name", r"\\?\C:\x", "D:"] {
            assert!(cfg.set_custom_folder(&id, Skills, Some(bad)).is_err(), "{bad:?}");
        }
        assert_eq!(cfg.set_custom_folder(&id, Agents, Some("")).unwrap_err(), "The Agents folder is empty");
        assert!(cfg.set_custom_folder(&id, Agents, Some("relative")).unwrap_err().starts_with("The Agents folder is not usable"));
        cfg.set_custom_folder(&id, Skills, Some(r"  D:\share\skills  ")).unwrap();
        assert_eq!(cfg.destinations.custom(&id).unwrap().folder(Skills), Some(r"D:\share\skills"));
    }

    #[test]
    fn removing_a_destination_forgets_its_choices_but_not_the_others() {
        let mut cfg = config();
        let id = cfg.add_custom_destination("Share").unwrap();
        cfg.set_custom_folder(&id, Skills, Some(r"D:\share")).unwrap();
        cfg.set_destination_default(&id, Skills, Some(true)).unwrap();
        cfg.set_destination_default(CODEX, Skills, Some(true)).unwrap();
        cfg.set_source_route("kit", &id, Skills, Some(false)).unwrap();
        cfg.set_source_route("kit", CODEX, Skills, Some(false)).unwrap();
        cfg.remove_custom_destination(&id).unwrap();
        assert!(!cfg.destinations.defaults.contains_key(&id));
        assert_eq!(cfg.sources()[0].destinations.keys().collect::<Vec<_>>(), vec![CODEX]);
        assert!(cfg.remove_custom_destination(&id).is_err());
    }

    #[test]
    fn unknown_destination_ids_in_a_source_are_ignored_not_errors() {
        let mut cfg = config();
        cfg.edit(|sources, _| sources[0].destinations.insert("custom-9".into(), Routes { skills: Some(true), ..Routes::default() }));
        assert!(cfg.extra_destinations("kit", Skills).is_empty());
        assert_eq!(cfg.route("kit", "custom-9", Skills), Route { on: false, from: RouteFrom::BuiltIn });
    }

    #[test]
    fn the_list_tells_a_screen_what_each_destination_takes() {
        let mut cfg = config();
        cfg.set_destination_default(CODEX, Skills, Some(true)).unwrap();
        let list = cfg.destination_list();
        let ids: Vec<&str> = list.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, [COPILOT, CLAUDE, CODEX]);
        let supported = |d: &DestinationInfo| d.types.iter().filter(|t| t.supported).map(|t| t.kind).collect::<Vec<_>>();
        assert_eq!(supported(&list[0]), [Skills, Agents, Instructions, Plugins]);
        assert_eq!(supported(&list[1]), [Skills]);
        assert_eq!(list[2].types[0].default, Route { on: true, from: RouteFrom::Settings });
        assert_eq!(list[1].name, "Claude Code");
    }

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |key| vars.iter().find(|(k, _)| *k == key).map(|(_, v)| OsString::from(v))
    }

    #[test]
    fn built_in_roots_are_the_official_ones_outside_isolation() {
        let vars = [("USERPROFILE", r"C:\Users\someone")];
        assert_eq!(builtin_root(CLAUDE, &env(&vars)).unwrap(), Path::new(r"C:\Users\someone\.claude\skills"));
        assert_eq!(builtin_root(CODEX, &env(&vars)).unwrap(), Path::new(r"C:\Users\someone\.agents\skills"));
        assert!(builtin_root(COPILOT, &env(&vars)).is_err());
    }

    #[test]
    fn an_isolated_copy_fails_closed_and_never_derives_a_root_from_the_profile() {
        for mode in ["TSS_HOME", "TSS_TEST_ROOT", "TSS_SKILLS_DIR", "TSS_AGENTS_DIR"] {
            let vars = [("USERPROFILE", r"C:\Users\someone"), (mode, r"D:\sandbox")];
            for (dest, key) in [(CLAUDE, "TSS_CLAUDE_SKILLS_DIR"), (CODEX, "TSS_CODEX_SKILLS_DIR")] {
                assert!(builtin_root(dest, &env(&vars)).unwrap_err().contains(key), "{mode} {dest}");
            }
        }
    }

    #[test]
    fn an_isolated_root_must_be_a_throwaway_folder() {
        let home = ("TSS_HOME", r"D:\sandbox\home");
        let profile = ("USERPROFILE", r"C:\Users\someone");
        let ok = [home, profile, ("TSS_CLAUDE_SKILLS_DIR", r"D:\sandbox\claude\skills")];
        assert_eq!(builtin_root(CLAUDE, &env(&ok)).unwrap(), Path::new(r"D:\sandbox\claude\skills"));
        for bad in [
            r"C:\Users\someone\.claude\skills",
            r"C:\Users\someone\.CLAUDE",
            r"C:\Users\someone\.agents\skills",
            r"C:\Users\someone\.copilot\skills",
            r"C:\Users\someone",
            "relative",
            "",
        ] {
            let vars = [home, profile, ("TSS_CLAUDE_SKILLS_DIR", bad)];
            assert!(builtin_root(CLAUDE, &env(&vars)).is_err(), "{bad}");
        }
        let vars = [home, ("TSS_CLAUDE_SKILLS_DIR", r"D:\sandbox\claude")];
        assert!(builtin_root(CLAUDE, &env(&vars)).is_err(), "cannot check the profile without USERPROFILE");
        assert!(custom_root(Skills, r"C:\Users\someone\.agents\skills", &env(&[home, profile])).is_err());
        assert_eq!(custom_root(Skills, r"D:\sandbox\share", &env(&[home, profile])).unwrap(), Path::new(r"D:\sandbox\share"));
    }

    #[test]
    fn every_destination_has_files_of_its_own() {
        assert_eq!(state_file_name(COPILOT), "state.json");
        assert_eq!(skill_work_name(COPILOT), ".tss-work");
        assert_eq!(leaf_work_name(COPILOT), ".tss-leaf-work");
        let names: Vec<String> = [CLAUDE, CODEX, "custom-1"].iter().flat_map(|d| [state_file_name(d), skill_work_name(d), leaf_work_name(d)]).collect();
        let unique: std::collections::HashSet<&String> = names.iter().collect();
        assert_eq!(unique.len(), names.len());
        assert_eq!(skill_work_name(CODEX), ".tss-work-codex");
    }
}
