//! Video collection policy and DVD package coordinates.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub const MODULE: &str = "org.junk.video";
pub const INSPECT: &str = "org.junk.video.dvd-structure";

pub struct Video;

pub enum DvdSource {
    Image(usize),
    Directory(String),
}

fn folder(name: &str) -> Option<&str> {
    let (dir, basename) = name.rsplit_once('/')?;
    if !basename.eq_ignore_ascii_case("VIDEO_TS.IFO")
        || !dir.rsplit('/').next()?.eq_ignore_ascii_case("VIDEO_TS")
    {
        return None;
    }
    Some(dir)
}

/// The files a native DVD reader may see, under controlled names: the image as
/// `disc.iso`, or the DVD folder's IFO, BUP and VOB files in upper case. Other
/// files in the package (logs, extras) stay out of the reader's view. `None`
/// when two members would get the same name.
pub fn reader_members(
    names: &[PackageFileName],
    input: &DvdSource,
) -> Option<Vec<(usize, String)>> {
    let mut members = Vec::new();
    let mut seen = BTreeSet::new();
    for (index, name) in names.iter().enumerate() {
        let basename = match input {
            DvdSource::Image(selected) if index == *selected => "disc.iso".to_owned(),
            DvdSource::Directory(dir) => {
                let Some((parent, basename)) = name.as_str().rsplit_once('/') else {
                    continue;
                };
                let basename = basename.to_ascii_uppercase();
                if parent != dir || !dvd_member(&basename) {
                    continue;
                }
                basename
            }
            _ => continue,
        };
        if !seen.insert(basename.clone()) {
            return None;
        }
        members.push((index, basename));
    }
    Some(members)
}

fn dvd_member(name: &str) -> bool {
    if matches!(name, "VIDEO_TS.IFO" | "VIDEO_TS.BUP" | "VIDEO_TS.VOB") {
        return true;
    }
    let bytes = name.as_bytes();
    bytes.len() == 12
        && bytes.starts_with(b"VTS_")
        && bytes[4..6].iter().all(u8::is_ascii_digit)
        && bytes[6] == b'_'
        && bytes[7].is_ascii_digit()
        && matches!(&bytes[8..], b".IFO" | b".BUP" | b".VOB")
}

pub fn evidence_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".log", ".map", ".sha256", ".sha1", ".md5", ".sfv", ".key", ".keys", ".css",
    ]
    .iter()
    .any(|suffix| lower.ends_with(suffix))
}

pub fn dvd_source(names: &[PackageFileName]) -> Option<DvdSource> {
    let mut sources = names.iter().enumerate().filter_map(|(index, name)| {
        if let Some(dir) = folder(name.as_str()) {
            Some(DvdSource::Directory(dir.into()))
        } else if name.as_str().to_ascii_lowercase().ends_with(".iso") {
            Some(DvdSource::Image(index))
        } else {
            None
        }
    });
    let first = sources.next()?;
    sources.next().is_none().then_some(first)
}

/// Each sidecar belongs to the longest matching image stem in its directory.
pub fn image_packages(names: &[PackageFileName]) -> Vec<import_discovery::DiscoveredImportPackage> {
    let lower: Vec<_> = names
        .iter()
        .map(|name| name.as_str().to_ascii_lowercase())
        .collect();
    let mut images = BTreeMap::new();
    let mut packages = Vec::new();
    for (index, name) in lower.iter().enumerate() {
        if let Some(stem) = name.strip_suffix(".iso") {
            // A caller with case-colliding inputs must validate the package inventory.
            images.entry(stem).or_insert(packages.len());
            packages.push(import_discovery::DiscoveredImportPackage {
                label: names[index].as_str().rsplit('/').next().unwrap().to_owned(),
                file_indices: vec![index],
            });
        }
    }
    for (index, name) in lower
        .iter()
        .enumerate()
        .filter(|(_, name)| evidence_name(name))
    {
        let basename_start = name.rfind('/').map_or(0, |index| index + 1);
        let owner = name[basename_start..]
            .rmatch_indices('.')
            .find_map(|(dot, _)| images.get(&name[..basename_start + dot]));
        if let Some(&owner) = owner {
            packages[owner].file_indices.push(index);
        }
    }
    for package in &mut packages {
        package.file_indices.sort_unstable();
    }
    packages
}

fn discover(names: &[PackageFileName]) -> Vec<import_discovery::DiscoveredImportPackage> {
    // Deepest DVD root first. A sibling ISO and its sidecars remain a separate
    // package, including when they share the DVD folder's parent.
    let lower: Vec<_> = names
        .iter()
        .map(|name| name.as_str().to_ascii_lowercase())
        .collect();
    let by_name: BTreeMap<_, _> = lower
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect();
    let mut packages = image_packages(names);
    let mut used: BTreeSet<_> = packages
        .iter()
        .flat_map(|p| p.file_indices.iter().copied())
        .collect();
    let mut roots: Vec<_> = names
        .iter()
        .filter_map(|name| {
            let dir = folder(name.as_str())?;
            Some(dir.rsplit_once('/').map_or("", |(root, _)| root))
        })
        .collect();
    roots.sort_unstable_by_key(|root| std::cmp::Reverse(root.len()));
    roots.dedup();
    for root in roots {
        let prefix = if root.is_empty() {
            String::new()
        } else {
            format!("{}/", root.to_ascii_lowercase())
        };
        let files: Vec<_> = by_name
            .range(prefix.as_str()..)
            .take_while(|(name, _)| name.starts_with(&prefix))
            .map(|(_, index)| *index)
            .filter(|index| !used.contains(index))
            .collect();
        let members = files
            .iter()
            .map(|index| names[*index].clone())
            .collect::<Vec<_>>();
        if !matches!(dvd_source(&members), Some(DvdSource::Directory(_))) {
            continue;
        }
        used.extend(files.iter().copied());
        packages.push(import_discovery::DiscoveredImportPackage {
            label: if root.is_empty() {
                "DVD folder"
            } else {
                root.rsplit('/').next().unwrap()
            }
            .into(),
            file_indices: files,
        });
    }
    packages
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DvdInspection {
    pub inspection_error: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reader_unavailable: bool,
    pub reader: String,
    pub titles: Vec<DvdTitle>,
    pub capture_maps: Vec<DvdReadMap>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DvdTitle {
    pub number: u16,
    pub seconds: f64,
    pub angles: Option<u8>,
    pub title_set: u16,
    pub title_in_set: u16,
    pub chapters: Vec<DvdChapter>,
    pub audio: Vec<DvdTrack>,
    pub subtitles: Vec<DvdTrack>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DvdChapter {
    pub number: u16,
    pub seconds: f64,
    pub first_cell: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DvdTrack {
    pub number: u16,
    pub language: Option<String>,
    pub format: Option<String>,
    pub channels: Option<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DvdReadMap {
    pub file_index: usize,
    pub reported_finished_bytes: u64,
    pub reported_unreadable_bytes: u64,
    pub reported_unresolved_bytes: u64,
    pub covers_image: bool,
}

impl CollectionModule for Video {
    fn ingest_policy(&self) -> IngestPolicy {
        IngestPolicy {
            create_entry: false,
            create_physical_copy: false,
            accepts_selected_inbox_files: true,
            post_publication_operation: Some(INSPECT),
        }
    }

    fn import_visibility(&self, name: &str) -> Option<Visibility> {
        evidence_name(name).then_some(Visibility::Curators)
    }

    fn descriptor(&self) -> ModuleDescriptor {
        let mut value = descriptor(MODULE, "Video", vec![]);
        value.capabilities.push(Capability {
            id: CapabilityId::new(INSPECT).unwrap(),
            display_name: "Inspect DVD structure".into(),
            availability: Availability::Available,
            scope: OperationScope::CollectionDomain,
        });
        value
    }
    fn discover_imports(
        &self,
        names: &[PackageFileName],
    ) -> Vec<import_discovery::DiscoveredImportPackage> {
        discover(names)
    }
    fn import_readiness(&self, names: &[PackageFileName], _: Option<usize>) -> ImportReadiness {
        ImportReadiness {
            anchors: vec![],
            blockers: if dvd_source(names).is_some() {
                vec![]
            } else {
                vec![IngestBlocker {
                    kind: IngestBlockerKind::UnsupportedPackage,
                    message: "Choose one ISO or DVD folder per package to inspect it.".into(),
                    blocks_analysis: true,
                    blocks_preservation: false,
                }]
            },
        }
    }
    fn validate_current(&self, data: &ModuleData) -> ModuleResult<()> {
        if data
            .payload
            .value()
            .map_err(ModuleError::HostError)?
            .is_object()
        {
            Ok(())
        } else {
            Err(ModuleError::Invalid(
                "Video fields must be an object".into(),
            ))
        }
    }
    fn apply_edit(&self, current: &ModuleData, edit: &RawJson) -> ModuleResult<ModuleData> {
        if edit
            .value()
            .map_err(ModuleError::HostError)?
            .as_object()
            .is_some_and(|fields| fields.is_empty())
        {
            Ok(current.clone())
        } else {
            Err(ModuleError::Invalid(
                "Video has no editable module fields".into(),
            ))
        }
    }
    fn validate_metadata_overrides(&self, overrides: &ModuleData) -> ModuleResult<()> {
        self.validate_current(overrides)
    }
    fn present(&self, data: &ModuleData) -> ModuleResult<ModulePresentation> {
        Ok(basic_presentation(data, self.descriptor()))
    }
    fn scan_inputs(
        &self,
        operation: &CapabilityId,
        inventory: &PackageInventory,
        input: &RawJson,
    ) -> ModuleResult<scan_inputs::ScanInputs> {
        if operation.as_str() != INSPECT {
            return Err(ModuleError::UnknownCapability(operation.to_string()));
        }
        let mut plan = scan_inputs::ScanInputs::new(input)?;
        if !input
            .value()
            .map_err(ModuleError::HostError)?
            .as_object()
            .is_some_and(|fields| fields.is_empty())
        {
            return Err(ModuleError::Invalid(
                "DVD inspection takes no options".into(),
            ));
        }
        let names: Vec<_> = inventory
            .files
            .iter()
            .map(|file| file.display_name.clone())
            .collect();
        if dvd_source(&names).is_none() {
            plan.blockers
                .push("Choose an archive containing one ISO or DVD folder.".into());
        }
        Ok(plan)
    }
    fn operate(
        &self,
        request: OperationRequest,
        host: &dyn ModuleHost,
    ) -> ModuleResult<OperationOutput> {
        let OperationEntity::Representation(id) = request.entity else {
            return Err(ModuleError::AccessDenied);
        };
        let access = host.representation_access(id)?;
        let inventory = host.package_inventory(access)?;
        let plan = self.scan_inputs(&request.capability, &inventory, &request.input)?;
        if let Some(blocker) = plan.blockers.first() {
            return Err(ModuleError::Invalid(blocker.clone()));
        }
        Ok(OperationOutput {
            value: RawJson::from_value(
                serde_json::to_value(host.inspect_dvd(access)?)
                    .map_err(|error| ModuleError::Invalid(error.to_string()))?,
            ),
        })
    }
    fn operation_report(
        &self,
        _: &CapabilityId,
        result: &RawJson,
    ) -> ModuleResult<(OperationSupport, Vec<String>)> {
        let result: DvdInspection = result.parse().map_err(ModuleError::HostError)?;
        let Some(reason) = result.inspection_error else {
            return Ok((OperationSupport::Supported, vec![]));
        };
        let support = if result.reader_unavailable {
            OperationSupport::UnavailableDependency {
                dependency: "lsdvd".into(),
                reason: reason.clone(),
            }
        } else {
            OperationSupport::UnsupportedLayout {
                reason: reason.clone(),
            }
        };
        Ok((support, vec![reason]))
    }
    fn validate_operation_result(
        &self,
        capability: &CapabilityId,
        result: &RawJson,
    ) -> ModuleResult<()> {
        if capability.as_str() != INSPECT {
            return Err(ModuleError::UnknownCapability(capability.to_string()));
        }
        let result: DvdInspection = result.parse().map_err(ModuleError::HostError)?;
        let valid = |n: f64| n.is_finite() && n >= 0.0;
        let mut numbers = BTreeSet::new();
        if (result.titles.is_empty() && result.inspection_error.is_none())
            || result.titles.len() > 99
            || result.titles.iter().any(|title| {
                title.number == 0
                    || title.number > 99
                    || !numbers.insert(title.number)
                    || title.title_set == 0
                    || title.title_in_set == 0
                    || !valid(title.seconds)
                    || title.angles.is_some_and(|n| !(1..=9).contains(&n))
                    || title.audio.len() > 8
                    || title.subtitles.len() > 32
                    || title.chapters.iter().enumerate().any(|(i, chapter)| {
                        usize::from(chapter.number) != i + 1
                            || chapter.first_cell == 0
                            || !valid(chapter.seconds)
                    })
            })
        {
            return Err(ModuleError::Invalid("Invalid DVD title table".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovery_keeps_disc_roots_disjoint_and_sidecars_with_their_image() {
        let paths = [
            "films/film.iso",
            "films/film.map",
            "season/disc1/VIDEO_TS/VIDEO_TS.IFO",
            "season/disc1/VIDEO_TS/VTS_01_1.VOB",
            "season/disc1/EXTRAS/readme.txt",
            "season/disc2/VIDEO_TS/VIDEO_TS.IFO",
            "season/disc2/VIDEO_TS/VTS_01_1.VOB",
            "unassigned.log",
        ];
        let names = paths
            .iter()
            .map(|name| PackageFileName::new(*name).unwrap())
            .collect::<Vec<_>>();
        let groups = discover(&names);
        assert_eq!(groups.len(), 3);
        let memberships = groups
            .iter()
            .map(|group| {
                group
                    .file_indices
                    .iter()
                    .map(|index| paths[*index])
                    .collect::<BTreeSet<_>>()
            })
            .collect::<Vec<_>>();
        assert!(memberships.contains(&BTreeSet::from(["films/film.iso", "films/film.map"])));
        assert!(memberships.contains(&BTreeSet::from([
            "season/disc1/VIDEO_TS/VIDEO_TS.IFO",
            "season/disc1/VIDEO_TS/VTS_01_1.VOB",
            "season/disc1/EXTRAS/readme.txt"
        ])));
        assert!(
            memberships
                .iter()
                .all(|group| !group.contains("unassigned.log"))
        );
    }
    #[test]
    fn sidecar_belongs_to_the_longest_matching_stem_in_the_same_directory() {
        let names = [
            "film.iso",
            "film.cut.ISO",
            "film.cut.read.map",
            "FILM.log",
            "film.notes/foreign.log",
            "other/film.cut.log",
        ]
        .map(|name| PackageFileName::new(name).unwrap());
        let groups = discover(&names);
        assert_eq!(groups[0].file_indices, [0, 3]);
        assert_eq!(groups[1].file_indices, [1, 2]);
    }

    #[test]
    fn ambiguous_package_can_be_preserved_but_cannot_be_inspected() {
        let names = ["a.iso", "b.iso"].map(|name| PackageFileName::new(name).unwrap());
        let readiness = Video.import_readiness(&names, None);
        assert!(readiness.blockers.iter().any(|issue| issue.blocks_analysis));
        assert!(
            readiness
                .blockers
                .iter()
                .all(|issue| !issue.blocks_preservation)
        );
    }
}
