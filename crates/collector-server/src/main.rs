use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use collector_app::CollectionTypeAdministrationService;
use collector_client::{Endpoint, Pairing, Route};
use collector_core::*;
use collector_providers::{
    ACCURATERIP_PROVIDER_ID, AccurateRipProvider, CoverArtArchiveProvider, LOCAL_DAT_PROVIDER_ID,
    LocalDatProvider, LocalDatSource, MusicBrainzProvider,
};
use collector_server::{AppState, router};
use collector_store::Store;
use serde::{Deserialize, Serialize};
use std::{net::SocketAddr, path::PathBuf, sync::Arc};

#[derive(Parser)]
#[command(
    name = "junk-collector",
    version,
    about = "Self-hosted collection server"
)]
struct Cli {
    #[arg(long, default_value = "collector.toml")]
    config: PathBuf,
    /// Require the archive to be mounted from this NFS source.
    #[arg(long, global = true, env = "COLLECTOR_NFS_SOURCE")]
    nfs_source: Option<String>,
    #[command(subcommand)]
    command: Command,
}
impl Cli {
    fn archive_mount(
        &self,
        configured: Option<collector_store::ArchiveMount>,
    ) -> Result<Option<collector_store::ArchiveMount>> {
        if let Some(source) = &self.nfs_source {
            anyhow::ensure!(
                configured
                    .as_ref()
                    .is_none_or(|mount| mount.nfs_source == *source),
                "--nfs-source conflicts with archive_mount in the configuration"
            );
            Ok(Some(collector_store::ArchiveMount {
                nfs_source: source.clone(),
            }))
        } else {
            Ok(configured)
        }
    }
}
#[derive(Subcommand)]
enum Command {
    /// Create the first account, TLS identity and configuration. Stop the server first.
    Setup {
        #[arg(long, default_value = "owner")]
        username: String,
    },
    /// Attach an existing archive to this state directory. Stop the server first.
    EnrollArchive,
    /// Check the configuration.
    Doctor,
    Serve,
    Reindex,
    /// Write a full backup. Stop the server first.
    Backup {
        #[arg(long)]
        destination: PathBuf,
    },
    /// Export collections and originals, without accounts or configuration. Stop the server first.
    ExportArchive {
        #[arg(long)]
        destination: PathBuf,
    },
    /// Verify an archive export.
    ValidateArchiveExport {
        #[arg(long)]
        export: PathBuf,
    },
    /// Import an archive export into an empty archive directory.
    ImportArchive {
        #[arg(long)]
        export: PathBuf,
        #[arg(long)]
        archive: PathBuf,
    },
    /// Verify a backup.
    ValidateBackup {
        #[arg(long)]
        backup: PathBuf,
    },
    /// Restore a backup into empty directories; --config is the new configuration file.
    Restore {
        #[arg(long)]
        backup: PathBuf,
        #[arg(long)]
        archive: PathBuf,
        #[arg(long)]
        state: PathBuf,
        /// Restore only the archive, with new accounts and server identity.
        #[arg(long)]
        archive_only: bool,
    },
    /// List collections that have no owner. Stop the server first.
    UnownedCollections {
        #[arg(long, default_value_t = 50)]
        limit: u16,
        #[arg(long)]
        cursor: Option<CollectionId>,
    },
    /// Make an account the owner of a collection that has none. Stop the server first.
    RecoverCollectionOwner {
        #[arg(long)]
        collection_id: CollectionId,
        #[arg(long)]
        username: String,
    },
    /// Split one or more captures out of an entry into a new entry. Stop the server first.
    SplitCaptures {
        #[arg(long)]
        item_id: ItemId,
        #[arg(long, required = true)]
        capture_id: Vec<CaptureId>,
        /// Keep the parent entry's chosen release and details on the split-off entry.
        #[arg(long)]
        preserve_release: bool,
        #[arg(long)]
        username: String,
    },
    /// Report duplicate provider snapshots. Stop the server first.
    InspectSnapshotDuplicates,
    /// Deduplicate provider snapshots using a plan and a backup. Stop the server first.
    ApplySnapshotDuplicates {
        #[arg(long)]
        plan: PathBuf,
        #[arg(long)]
        backup: PathBuf,
    },
    /// Show whether a collection can be assigned a type.
    InspectCollectionType {
        #[arg(long)]
        collection_id: CollectionId,
    },
    /// Assign a collection to a module. Stop the server first.
    AssignCollectionType {
        #[arg(long)]
        collection_id: CollectionId,
        #[arg(long)]
        expected_revision: u64,
        #[arg(long)]
        module: String,
    },
    /// Reset an account password (read from stdin). Stop the server first.
    RecoverAccount {
        #[arg(long)]
        username: String,
        /// State directory (the one containing private.sqlite), if not using --config.
        #[arg(long)]
        state: Option<PathBuf>,
    },
    /// List accounts. Stop the server first.
    Accounts {
        /// State directory (the one containing private.sqlite), if not using --config.
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(long, default_value_t = 50)]
        limit: u16,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Show storage locations.
    Paths,
    /// Print pairing data for native clients.
    Pairing,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    archive: PathBuf,
    state: PathBuf,
    archive_mount: Option<collector_store::ArchiveMount>,
    public_bind: SocketAddr,
    private_bind: SocketAddr,
    private_tls_bind: Option<SocketAddr>,
    lan_bind: SocketAddr,
    local_playback_bind: Option<SocketAddr>,
    local_playback_enabled: bool,
    remote_media_allowed: bool,
    remote_media: Option<collector_server::remote_media::Configuration>,
    multi_user: bool,
    exposure: Exposure,
    authentication_origin: Option<String>,
    inboxes: std::collections::BTreeMap<String, PathBuf>,
    dat_sources: std::collections::BTreeMap<String, DatSourceConfig>,
    providers: ProviderConfig,
    encoders: EncoderConfig,
    audio_cache: AudioCacheFileConfig,
    jobs: collector_app::JobSettings,
    backup_reminder: Option<collector_app::BackupReminderSettings>,
    tls_names: Vec<String>,
    allowed_origins: Vec<String>,
    endpoints: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DatSourceConfig {
    path: PathBuf,
    system: String,
    catalog: String,
    byte_domain: String,
    #[serde(default = "default_domain_version")]
    byte_domain_version: u32,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct EncoderConfig {
    /// FFmpeg executable for audio conversion (playback and downloads).
    /// Defaults to `ffmpeg` on PATH.
    ffmpeg: Option<PathBuf>,
    /// Retired saved-format encoder settings kept for config upgrade tolerance.
    #[serde(default, skip_serializing)]
    flac: Option<PathBuf>,
    #[serde(default, skip_serializing)]
    opus: Option<PathBuf>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct AudioCacheFileConfig {
    /// Directory outside the archive for cached track conversions.
    /// Defaults to `{state}/audio-cache`, which backups skip.
    path: Option<PathBuf>,
    /// Maximum cache size in bytes. `0` disables caching.
    max_bytes: u64,
    /// Number of upcoming tracks to pre-convert behind foreground work.
    tracks_ahead: u8,
}

impl Default for AudioCacheFileConfig {
    fn default() -> Self {
        let defaults = collector_app::AudioCachePolicy::default();
        Self {
            path: None,
            max_bytes: defaults.max_bytes,
            tracks_ahead: defaults.tracks_ahead,
        }
    }
}

impl AudioCacheFileConfig {
    fn policy(&self) -> collector_app::AudioCachePolicy {
        collector_app::AudioCachePolicy {
            max_bytes: self.max_bytes,
            tracks_ahead: self.tracks_ahead,
        }
    }

    fn resolve_path(&self, state: &std::path::Path) -> PathBuf {
        self.path
            .clone()
            .unwrap_or_else(|| state.join(collector_app::DEFAULT_AUDIO_CACHE_DIR))
    }

    fn validate(&self, archive: &std::path::Path, state: &std::path::Path) -> Result<PathBuf> {
        self.policy().validate()?;
        let resolved = self.resolve_path(state);
        // Resolve intermediate symlinks/.. via filesystem semantics without
        // following the final component's symlink, so trailing `/` or `/.`
        // cannot disguise a symlinked cache root.
        let target_no_follow = resolve_parent_keep_final(&resolved)?;
        if std::fs::symlink_metadata(&target_no_follow)
            .is_ok_and(|meta| meta.file_type().is_symlink())
        {
            bail!(
                "audio_cache.path ({}) must not be a symlink; point it directly at a real directory",
                resolved.display()
            );
        }
        let cache_norm = normalize_path_for_overlap(&resolved)?;
        let archive_norm = normalize_path_for_overlap(archive)?;
        let state_norm = normalize_path_for_overlap(state)?;
        let default_norm = state_norm.join(collector_app::DEFAULT_AUDIO_CACHE_DIR);
        if cache_norm.starts_with(&archive_norm) || archive_norm.starts_with(&cache_norm) {
            bail!("audio_cache.path must be outside the archive directory");
        }
        if state_norm.starts_with(&cache_norm) {
            bail!("audio_cache.path must not be the state directory or a parent of it");
        }
        if cache_norm.starts_with(&state_norm) && cache_norm != default_norm {
            bail!(
                "audio_cache.path inside state must be {} (or move it outside state so backups skip it)",
                default_norm.display()
            );
        }
        Ok(resolved)
    }
}

/// Resolve intermediate symlinks and `..` components while leaving the final
/// normal component unfollowed (and stripping trailing `/` or `/.`), so
/// `symlink_metadata` inspects the target directory entry itself.
fn resolve_parent_keep_final(path: &std::path::Path) -> Result<PathBuf> {
    let abs = std::path::absolute(path)?;
    // Strip trailing `.` segments so `dir/.` and `dir/` expose `dir` as final component.
    let mut trimmed = PathBuf::new();
    for component in abs.components() {
        if !matches!(component, std::path::Component::CurDir) {
            trimmed.push(component.as_os_str());
        }
    }
    match (trimmed.parent(), trimmed.file_name()) {
        (Some(parent), Some(name)) => Ok(normalize_path_for_overlap(parent)?.join(name)),
        _ => normalize_path_for_overlap(&trimmed),
    }
}

/// Resolve `.`, `..`, and any symlinks (including dangling ones) to a canonical
/// normalized path so overlap checks cannot be bypassed via non-existent tails.
fn normalize_path_for_overlap(path: &std::path::Path) -> Result<PathBuf> {
    use std::path::Component;
    let mut current = std::path::absolute(path)?;
    for _ in 0..32 {
        let mut normalized = PathBuf::new();
        let mut followed_symlink = false;
        let components: Vec<_> = current.components().collect();
        for (idx, component) in components.iter().enumerate() {
            match component {
                Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
                Component::RootDir => normalized.push(component.as_os_str()),
                Component::CurDir => {}
                Component::ParentDir => {
                    normalized.pop();
                }
                Component::Normal(part) => {
                    normalized.push(part);
                    if let Ok(meta) = std::fs::symlink_metadata(&normalized)
                        && meta.file_type().is_symlink()
                    {
                        let target = std::fs::read_link(&normalized)?;
                        let mut next = if target.is_absolute() {
                            target
                        } else {
                            let mut parent = normalized.clone();
                            parent.pop();
                            parent.join(target)
                        };
                        for rest in &components[idx + 1..] {
                            next.push(rest.as_os_str());
                        }
                        current = next;
                        followed_symlink = true;
                        break;
                    }
                }
            }
        }
        if !followed_symlink {
            // Canonicalize the deepest existing prefix so case-insensitive
            // filesystems normalize case (e.g. ARCHIVE -> archive) before overlap checks.
            let mut cur = normalized.as_path();
            let mut tail = Vec::new();
            while !cur.exists() {
                let Some(name) = cur.file_name() else {
                    break;
                };
                tail.push(name.to_os_string());
                let Some(parent) = cur.parent() else {
                    break;
                };
                cur = parent;
            }
            let mut canonical = cur.canonicalize().unwrap_or_else(|_| cur.to_path_buf());
            for part in tail.into_iter().rev() {
                canonical.push(part);
            }
            return Ok(canonical);
        }
    }
    bail!("too many symlink levels in path {}", path.display());
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ProviderConfig {
    /// MusicBrainz requires an application name, version and contact address.
    musicbrainz_user_agent: Option<String>,
    acoustid_api_key: Option<String>,
    /// Optional personal access token for supplemental Discogs lookups.
    discogs_token: Option<String>,
}

fn default_domain_version() -> u32 {
    1
}
impl Default for Config {
    fn default() -> Self {
        Self {
            archive: ".collector/archive".into(),
            archive_mount: None,
            state: ".collector/state".into(),
            public_bind: "127.0.0.1:9841".parse().unwrap(),
            private_bind: "127.0.0.1:9842".parse().unwrap(),
            private_tls_bind: None,
            lan_bind: "0.0.0.0:9843".parse().unwrap(),
            local_playback_bind: Some("0.0.0.0:9845".parse().unwrap()),
            local_playback_enabled: true,
            remote_media_allowed: true,
            remote_media: None,
            multi_user: true,
            exposure: Exposure::default(),
            authentication_origin: None,
            inboxes: std::collections::BTreeMap::new(),
            dat_sources: std::collections::BTreeMap::new(),
            providers: ProviderConfig::default(),
            encoders: EncoderConfig::default(),
            audio_cache: AudioCacheFileConfig::default(),
            jobs: collector_app::JobSettings::default(),
            backup_reminder: None,
            tls_names: vec![
                "localhost".into(),
                "junk-collector.local".into(),
                "127.0.0.1".into(),
            ],
            allowed_origins: vec![
                "https://localhost:9843".into(),
                "https://junk-collector.local:9843".into(),
            ],
            endpoints: vec!["https://junk-collector.local:9843".into()],
        }
    }
}
fn local_origin(config: &Config) -> String {
    format!("http://localhost:{}", config.private_bind.port())
}
fn metadata_readiness(config: &ProviderConfig) {
    if config.musicbrainz_user_agent.is_some() {
        println!("Metadata: MusicBrainz and Cover Art Archive configured.");
    } else {
        println!(
            "Metadata: not configured. Set providers.musicbrainz_user_agent to enable MusicBrainz lookups."
        );
    }
}

fn instructions(config: &Config, path: &std::path::Path) {
    println!(
        "Workers: {} processing, {} copy, {} provider.",
        config.jobs.processing_workers,
        config.jobs.copy_workers,
        collector_app::PROVIDER_JOB_SLOTS
    );
    println!(
        "\nLocal management: {} (open on the server computer)",
        local_origin(config)
    );
    if config.tls_names.iter().any(|name| name == "localhost") {
        println!("Local HTTPS: https://localhost:{}", config.lan_bind.port());
    }
    for endpoint in &config.endpoints {
        println!("Advertised HTTPS: {endpoint}");
    }
    if let Some(bind) = config
        .local_playback_bind
        .filter(|_| config.local_playback_enabled)
    {
        println!("Local playback: {bind} (TCP and UDP)");
    }
    println!(
        "Remote audio: {}",
        if config.remote_media_allowed {
            "enabled"
        } else {
            "disabled"
        }
    );
    let certificate = config.state.join("tls/cert.pem");
    if let Ok(file) = std::fs::File::open(&certificate) {
        use std::io::Read;
        let mut bytes = Vec::new();
        if file.take(65_537).read_to_end(&mut bytes).is_ok() && bytes.len() <= 65_536 {
            let location = std::path::absolute(&certificate).unwrap_or(certificate);
            println!("Certificate: {}", location.display());
            println!("Certificate SHA-256: {}", Digest::sha256(&bytes).hex);
        }
    }
    metadata_readiness(&config.providers);
    println!(
        "Public proxy upstream: http://{} (curation={}, administration={})",
        config.public_bind,
        config.exposure.public_curation || config.exposure.public_administration,
        config.exposure.public_administration
    );
    println!("LAN HTTPS: {}", config.lan_bind);
    println!(
        "Configuration: {} (restart to apply changes)",
        path.display()
    );
    if !config.allowed_origins.contains(&local_origin(config)) {
        println!("WARNING: local management origin is not allowed. Run setup to fix it.");
    }
    println!();
}

/// What the configuration file sets, as shown in Settings → Server → Server
/// file settings. `ffmpeg_version` is the version reported by FFmpeg at start.
/// Secrets never enter it: only whether they are set.
fn file_settings(
    config: &Config,
    path: &std::path::Path,
    ffmpeg_version: Option<&str>,
) -> collector_server::ServerFileSettings {
    use collector_server::{
        AudioCacheFileSetting, BackupReminderFileSetting, EncoderSetting, EncoderState,
        InboxSetting, ListenerAccess, ListenerSetting,
    };
    let shown = |path: &std::path::Path| {
        std::path::absolute(path)
            .unwrap_or_else(|_| path.to_path_buf())
            .display()
            .to_string()
    };
    let listener = |option: &str, address: SocketAddr, access| ListenerSetting {
        option: option.into(),
        address: address.to_string(),
        access,
    };
    let mut listeners = vec![
        listener("private_bind", config.private_bind, ListenerAccess::Private),
        listener("public_bind", config.public_bind, ListenerAccess::Public),
        listener("lan_bind", config.lan_bind, ListenerAccess::Public),
    ];
    if let Some(address) = config.private_tls_bind {
        listeners.push(listener(
            "private_tls_bind",
            address,
            ListenerAccess::Private,
        ));
    }
    if let Some(address) = config
        .local_playback_bind
        .filter(|_| config.local_playback_enabled)
    {
        listeners.push(listener(
            "local_playback_bind",
            address,
            ListenerAccess::Playback,
        ));
    }
    let ffmpeg_path = config
        .encoders
        .ffmpeg
        .as_ref()
        .map_or_else(|| "ffmpeg".into(), |value| value.display().to_string());
    collector_server::ServerFileSettings {
        path: shown(path),
        archive: shown(&config.archive),
        state: shown(&config.state),
        multi_user: config.multi_user,
        listeners,
        allowed_origins: config.allowed_origins.clone(),
        endpoints: config.endpoints.clone(),
        tls_names: config.tls_names.clone(),
        authentication_origin: config.authentication_origin.clone(),
        exposure: config.exposure,
        remote_media_allowed: config.remote_media_allowed,
        remote_media_address: config
            .remote_media
            .as_ref()
            .map(|remote| remote.base_url.clone()),
        encoders: vec![EncoderSetting {
            tool: "ffmpeg".into(),
            path: Some(ffmpeg_path),
            state: if ffmpeg_version.is_some() {
                EncoderState::Found
            } else {
                EncoderState::Unavailable
            },
            version: ffmpeg_version.map(str::to_owned),
        }],
        jobs: config.jobs,
        audio_cache: AudioCacheFileSetting {
            path: shown(&config.audio_cache.resolve_path(&config.state)),
            max_bytes: config.audio_cache.max_bytes,
            tracks_ahead: config.audio_cache.tracks_ahead,
        },
        backup_reminder: config.backup_reminder.as_ref().map(|reminder| {
            BackupReminderFileSetting {
                after_days: reminder.after_days,
                externally_managed: reminder.externally_managed,
            }
        }),
        inboxes: config
            .inboxes
            .iter()
            .map(|(name, path)| InboxSetting {
                name: name.clone(),
                path: shown(path),
            })
            .collect(),
        musicbrainz_contact_set: config.providers.musicbrainz_user_agent.is_some(),
        acoustid_key_set: config.providers.acoustid_api_key.is_some(),
        discogs_token_set: config.providers.discogs_token.is_some(),
        catalog_files: config.dat_sources.len(),
    }
}

fn probe_ffmpeg(configured: Option<&PathBuf>) -> Option<String> {
    let default = PathBuf::from("ffmpeg");
    let path = configured.unwrap_or(&default);
    let version = match std::process::Command::new(path)
        .arg("-version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
    {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .unwrap_or("ffmpeg")
            .trim()
            .chars()
            .take(160)
            .collect::<String>(),
        Ok(output) => {
            eprintln!(
                "WARNING: FFmpeg unavailable at {}: exited with {}",
                path.display(),
                output.status
            );
            return None;
        }
        Err(error) => {
            eprintln!("WARNING: FFmpeg unavailable at {}: {error}", path.display());
            return None;
        }
    };
    let encoders_output = std::process::Command::new(path)
        .args(["-hide_banner", "-encoders"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output();
    let mut missing = Vec::new();
    if let Ok(output) = encoders_output
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let has_encoder = |name: &str| {
            stdout.lines().any(|line| {
                let mut parts = line.split_whitespace();
                let Some(flags) = parts.next() else {
                    return false;
                };
                flags.len() == 6 && flags.starts_with('A') && parts.next() == Some(name)
            })
        };
        if !has_encoder("flac") {
            missing.push("flac");
        }
        if !has_encoder("libopus") {
            missing.push("libopus");
        }
    }
    if !missing.is_empty() {
        eprintln!(
            "WARNING: FFmpeg at {} is missing required audio encoders: {}",
            path.display(),
            missing.join(", ")
        );
    }
    println!("FFmpeg encoder: {version}");
    Some(if missing.is_empty() {
        version
    } else {
        format!("{version} (missing: {})", missing.join(", "))
    })
}
async fn shutdown_signal() -> Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .context("install SIGTERM handler")?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result.context("wait for interrupt"),
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await.context("wait for interrupt")
}

fn password() -> Result<String> {
    use std::io::{IsTerminal, Read};
    if std::io::stdin().is_terminal() {
        let password = rpassword::prompt_password("Choose a password (at least 12 characters): ")?;
        let confirmation = rpassword::prompt_password("Repeat password: ")?;
        if password != confirmation {
            bail!("Passwords did not match");
        }
        return Ok(password);
    }
    let mut password = String::new();
    std::io::stdin().take(1026).read_to_string(&mut password)?;
    Ok(password.trim_end_matches(['\r', '\n']).to_owned())
}
fn tls(config: &Config, create: bool) -> Result<Pairing> {
    let root = config.state.join("tls");
    if !root.join("cert.pem").exists() {
        if !create {
            bail!("TLS identity missing; run setup first");
        }
        std::fs::create_dir_all(&root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
        }
        let certified = rcgen::generate_simple_self_signed(config.tls_names.clone())?;
        std::fs::write(root.join("key.pem"), certified.key_pair.serialize_pem())?;
        std::fs::write(root.join("cert.pem"), certified.cert.pem())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(root.join("key.pem"), std::fs::Permissions::from_mode(0o600))?;
        }
    }
    let pem = std::fs::read_to_string(root.join("cert.pem"))?;
    let endpoints = config
        .endpoints
        .iter()
        .map(|e| {
            Ok(Endpoint {
                url: e.parse()?,
                route: Route::Lan,
                latency_ms: None,
                healthy: true,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    // The caller fills in server_id from the store.
    Ok(Pairing {
        server_id: ServerId::new(),
        certificate_sha256: Digest::sha256(pem.as_bytes()).hex,
        certificate_pem: pem,
        endpoints,
    })
}
// Only the storage locations, so a broken listener/provider section cannot block recovery.
#[derive(Deserialize)]
#[serde(default)]
struct StoragePaths {
    state: PathBuf,
    archive: PathBuf,
    archive_mount: Option<collector_store::ArchiveMount>,
}
impl Default for StoragePaths {
    fn default() -> Self {
        let config = Config::default();
        Self {
            state: config.state,
            archive: config.archive,
            archive_mount: config.archive_mount,
        }
    }
}
fn storage_paths(config: &std::path::Path) -> Result<StoragePaths> {
    if !config.exists() {
        return Ok(StoragePaths::default());
    }
    toml::from_str(&std::fs::read_to_string(config).with_context(|| {
        format!(
            "Cannot read configuration {}; use --state to name the state directory",
            config.display()
        )
    })?)
    .with_context(|| {
        format!(
            "Cannot parse storage locations in {}; use --state to name the state directory",
            config.display()
        )
    })
}
fn account_storage(config: &std::path::Path, state: Option<&std::path::Path>) -> Result<PathBuf> {
    match state {
        Some(path) => Ok(path.to_owned()),
        None => Ok(storage_paths(config)?.state),
    }
}
#[tokio::main]
async fn main() -> Result<()> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let cli = Cli::parse();
    if let Command::ValidateArchiveExport { export } = &cli.command {
        let inventory = collector_store::validate_archive_export(export)?;
        println!("Archive export valid: {} files.", inventory.files.len());
        return Ok(());
    }
    if let Command::ImportArchive { export, archive } = &cli.command {
        if let Some(mount) = cli.archive_mount(None)? {
            collector_store::validate_remote_archive_target(archive, None, &mount)?;
        }
        collector_store::import_archive(export, archive)?;
        println!("Archive import complete: {}", archive.display());
        println!(
            "Next: point a configuration at this archive with a new state directory, run setup, then recover-collection-owner."
        );
        return Ok(());
    }
    if matches!(cli.command, Command::EnrollArchive) {
        let paths = storage_paths(&cli.config)?;
        Store::enroll_archive(
            &paths.archive,
            &paths.state,
            cli.archive_mount(paths.archive_mount)?,
        )?;
        println!("Archive enrolled.");
        return Ok(());
    }
    if let Command::ExportArchive { destination } = &cli.command {
        let paths = storage_paths(&cli.config)?;
        anyhow::ensure!(
            cli.config.is_file()
                && paths.archive.is_dir()
                && paths.state.join("private.sqlite").is_file(),
            "export requires an existing configuration, archive and state"
        );
        let store = Store::open_existing(
            &paths.archive,
            &paths.state,
            cli.archive_mount(paths.archive_mount.clone())?,
        )?;
        store.export_archive(destination)?;
        println!("Archive export written: {}", destination.display());
        return Ok(());
    }
    if matches!(
        cli.command,
        Command::UnownedCollections { .. } | Command::RecoverCollectionOwner { .. }
    ) {
        let paths = storage_paths(&cli.config)?;
        anyhow::ensure!(
            cli.config.is_file()
                && paths.archive.is_dir()
                && paths.state.join("private.sqlite").is_file(),
            "owner recovery requires an existing configuration, archive and state"
        );
        let store = Arc::new(Store::open_existing(
            &paths.archive,
            &paths.state,
            cli.archive_mount(paths.archive_mount.clone())?,
        )?);
        let service = collector_app::LocalOwnershipRecoveryService::new(store);
        match &cli.command {
            Command::UnownedCollections { cursor, limit } => {
                let page = service.unowned_collections(*cursor, *limit)?;
                for collection in page.items {
                    println!("{}\t{:?}", collection.id, collection.name);
                }
                if let Some(cursor) = page.next_cursor {
                    println!("More collections: unowned-collections --cursor {cursor}");
                }
            }
            Command::RecoverCollectionOwner {
                collection_id,
                username,
            } => {
                let grant = service.recover_owner(*collection_id, username)?;
                println!(
                    "{:?} is now owner of collection {}.",
                    grant.username, grant.collection_id
                );
            }
            _ => unreachable!(),
        }
        return Ok(());
    }
    if let Command::Backup { destination } = &cli.command {
        let paths = storage_paths(&cli.config)?;
        anyhow::ensure!(
            cli.config.is_file()
                && paths.archive.is_dir()
                && paths.state.join("private.sqlite").is_file(),
            "backup requires an existing configuration, archive and state"
        );
        let store = Store::open_existing(
            &paths.archive,
            &paths.state,
            cli.archive_mount(paths.archive_mount.clone())?,
        )?;
        store.backup(destination, &cli.config)?;
        println!("Backup written: {}", destination.display());
        println!("It contains credentials and TLS keys; keep it private.");
        return Ok(());
    }
    if let Command::ValidateBackup { backup } = &cli.command {
        let inventory = collector_store::validate_backup(backup)?;
        println!(
            "Backup valid: {} files; archive: {}; state: {}",
            inventory.files.len(),
            inventory.archive_root,
            inventory.state_root
        );
        return Ok(());
    }
    if let Command::Restore {
        backup,
        archive,
        state,
        archive_only,
    } = &cli.command
    {
        let inventory = collector_store::validate_backup(backup)?;
        let expected = inventory
            .files
            .iter()
            .find(|f| f.path == "collector.toml")
            .context("configuration missing from backup")?;
        anyhow::ensure!(
            expected.bytes.0 <= 4 * 1024 * 1024,
            "configuration exceeds 4 MiB"
        );
        let mut original = Vec::new();
        std::io::Read::read_to_end(
            &mut std::io::Read::take(
                std::fs::File::open(backup.join("collector.toml"))?,
                4 * 1024 * 1024 + 1,
            ),
            &mut original,
        )?;
        anyhow::ensure!(
            Digest::sha256(&original) == expected.digest,
            "configuration changed after validation"
        );
        let mut value: toml::Value = toml::from_str(std::str::from_utf8(&original)?)?;
        let archive = std::path::absolute(archive)?;
        let state = std::path::absolute(state)?;
        value["archive"] =
            toml::Value::String(archive.to_str().context("non-UTF8 archive path")?.into());
        value["state"] = toml::Value::String(state.to_str().context("non-UTF8 state path")?.into());
        if let Some(table) = value
            .get_mut("audio_cache")
            .and_then(toml::Value::as_table_mut)
        {
            table.remove("path");
        }
        if let Some(table) = value
            .get_mut("encoders")
            .and_then(toml::Value::as_table_mut)
        {
            table.remove("flac");
            table.remove("opus");
        }
        let retained_mount = value
            .get("archive_mount")
            .map(|value| value.clone().try_into::<collector_store::ArchiveMount>())
            .transpose()?;
        if let Some(mount) = cli.archive_mount(retained_mount)? {
            collector_store::validate_remote_archive_target(&archive, Some(&state), &mount)?;
            value["archive_mount"] = toml::Value::try_from(mount)?;
        }
        let configuration = toml::to_string_pretty(&value)?;
        let output = std::path::absolute(&cli.config)?;
        collector_store::restore_backup(
            backup,
            &archive,
            &state,
            &output,
            configuration.as_bytes(),
            if *archive_only {
                collector_app::RestoreScope::ArchiveOnly
            } else {
                collector_app::RestoreScope::Full
            },
        )?;
        println!("Restore complete. Configuration: {}", output.display());
        println!(
            "Archive: {}\nPrivate state: {}",
            archive.display(),
            state.display()
        );
        if *archive_only {
            println!("Next: run setup, then recover-collection-owner.");
        } else {
            println!("Do not run the original server and this copy at the same time.");
        }
        for field in ["inboxes", "dat_sources", "encoders"] {
            if let Some(paths) = value.get(field) {
                println!("Check {field} paths for this host (not copied): {paths}");
            }
        }
        println!("Check listener addresses, TLS names and origins, then run doctor.");
        return Ok(());
    }
    if matches!(cli.command, Command::Paths) {
        let paths = storage_paths(&cli.config)?;
        for (label, path) in [
            ("Configuration", cli.config.clone()),
            ("Account storage", paths.state.clone()),
            ("Public HTTPS certificate", paths.state.join("tls/cert.pem")),
            ("Archive", paths.archive),
        ] {
            let absolute = std::path::absolute(&path)?;
            println!(
                "{label}: {} ({})",
                absolute.display(),
                if absolute.exists() {
                    "exists"
                } else {
                    "missing"
                }
            );
        }
        return Ok(());
    }
    if let Command::Accounts {
        state,
        limit,
        cursor,
    } = &cli.command
    {
        let state = account_storage(&cli.config, state.as_deref())?;
        let accounts = Store::local_accounts(&state, cursor.as_deref(), *limit)?;
        for account in accounts.items {
            println!(
                "{}: {}, {}{}",
                account.username,
                if account.enabled {
                    "enabled"
                } else {
                    "disabled"
                },
                if account.administrator {
                    "administrator"
                } else {
                    "regular account"
                },
                if account.is_default {
                    ", default account"
                } else {
                    ""
                }
            );
        }
        if let Some(cursor) = accounts.next_cursor {
            println!("More accounts: accounts --cursor {cursor:?}");
        }
        return Ok(());
    }
    if let Command::RecoverAccount { state, username } = &cli.command {
        let state = account_storage(&cli.config, state.as_deref())?;
        println!(
            "Resetting {username:?} in {}. Sessions, paired apps, recovery codes and passkeys will be revoked.",
            std::path::absolute(&state)?.display()
        );
        Store::local_recover(
            &state,
            collector_app::LocalAccountSelector::Username(username.clone()),
            &password()?,
        )?;
        println!("Password reset for {username:?}.");
        return Ok(());
    }
    let mut config: Config = if cli.config.exists() {
        toml::from_str(&std::fs::read_to_string(&cli.config)?)?
    } else {
        Config::default()
    };
    config.archive_mount = cli.archive_mount(config.archive_mount.clone())?;
    config.jobs.validate()?;
    config
        .audio_cache
        .validate(&config.archive, &config.state)?;
    if let Some(remote) = &config.remote_media {
        remote.validate()?;
    }
    if let Some(reminder) = &config.backup_reminder {
        reminder.validate()?;
    }
    if !config.public_bind.ip().is_loopback() || !config.private_bind.ip().is_loopback() {
        bail!(
            "public_bind and private_bind must be loopback addresses; put a reverse proxy in front for remote access"
        );
    }
    if config
        .private_tls_bind
        .is_some_and(|address| address.ip().is_unspecified())
    {
        bail!("private_tls_bind must be a specific address, not 0.0.0.0 or ::");
    }
    let mut passkeys = if matches!(
        cli.command,
        Command::Setup { .. } | Command::Doctor | Command::Serve
    ) {
        let configuration = collector_server::passkeys::Configuration::from_origin(
            config.authentication_origin.as_deref(),
        )?;
        if let Some(reason) = configuration.unavailable_reason() {
            println!("{}", reason.message());
        } else {
            println!("Passkeys: enabled.");
        }
        Some(configuration)
    } else {
        None
    };
    if matches!(cli.command, Command::Doctor) {
        println!("Configuration: {}", cli.config.display());
        if !cli.config.exists() {
            bail!("Configuration missing; run setup first");
        }
        instructions(&config, &cli.config);
        let origin = local_origin(&config);
        if !config.allowed_origins.contains(&origin) {
            bail!("{origin} is missing from allowed_origins; run setup to add it");
        }
        if !config.state.join("private.sqlite").exists()
            || !config.state.join("tls/cert.pem").exists()
        {
            bail!("Account state or TLS identity missing; run setup");
        }
        if let Some(settings) = &config.backup_reminder {
            let history = if settings.externally_managed {
                None
            } else {
                collector_store::read_backup_history(&config.state)
                    .ok()
                    .flatten()
            };
            println!(
                "Backup reminder: {}",
                serde_json::to_string(&collector_app::backup_reminder(
                    settings,
                    history.as_ref(),
                    chrono::Utc::now()
                ))?
            );
        }
        if config.encoders.flac.is_some() || config.encoders.opus.is_some() {
            eprintln!(
                "NOTE: encoders.flac and encoders.opus are retired and ignored; audio conversion uses encoders.ffmpeg."
            );
        }
        probe_ffmpeg(config.encoders.ffmpeg.as_ref());
        if let Some(user_agent) = &config.providers.musicbrainz_user_agent {
            MusicBrainzProvider::new(user_agent)?;
            if let Some(key) = config
                .providers
                .acoustid_api_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                collector_providers::AcoustIdProvider::new(user_agent, key)?;
            }
            CoverArtArchiveProvider::new(user_agent)?;
        }
        println!("Configuration OK.");
        return Ok(());
    }
    if !cli.config.exists() && !matches!(cli.command, Command::Setup { .. }) {
        bail!("Configuration missing; run setup first");
    }
    let store = if matches!(cli.command, Command::Setup { .. }) {
        Store::initialize(&config.archive, &config.state, config.archive_mount.clone())?
    } else {
        Store::open_existing(&config.archive, &config.state, config.archive_mount.clone())?
    };
    let store = Arc::new(store.with_job_settings(config.jobs)?);
    match cli.command {
        Command::Doctor | Command::EnrollArchive => unreachable!(),
        Command::Setup { username } => {
            if store.user_count()? == 0 {
                println!(
                    "Archive: {}\nState: {}",
                    config.archive.display(),
                    config.state.display()
                );
                store.create_user(&username, &password()?, true)?;
                println!("Created account {username:?}.");
            } else {
                println!("Existing accounts and TLS identity kept.");
            }
            tls(&config, true)?;
            let origin = local_origin(&config);
            if !config.allowed_origins.contains(&origin) {
                config.allowed_origins.push(origin);
            }
            if cli.config.exists() {
                let backup = cli
                    .config
                    .with_extension(format!("toml.{}.bak", uuid::Uuid::new_v4()));
                std::fs::copy(&cli.config, &backup)?;
                println!("Previous configuration: {}", backup.display());
            }
            std::fs::write(&cli.config, toml::to_string_pretty(&config)?)?;
            instructions(&config, &cli.config);
            println!("Setup complete. Run serve to start the server.");
        }
        Command::RecoverAccount { .. } | Command::Accounts { .. } | Command::Paths => {
            unreachable!()
        }
        Command::Backup { .. }
        | Command::ExportArchive { .. }
        | Command::ValidateArchiveExport { .. }
        | Command::ImportArchive { .. }
        | Command::ValidateBackup { .. }
        | Command::Restore { .. }
        | Command::UnownedCollections { .. }
        | Command::RecoverCollectionOwner { .. } => {
            unreachable!()
        }
        Command::InspectSnapshotDuplicates => {
            println!(
                "{}",
                serde_json::to_string_pretty(&store.inspect_snapshot_duplicates()?)?
            );
        }
        Command::ApplySnapshotDuplicates { plan, backup } => {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(
                &mut std::io::Read::take(std::fs::File::open(plan)?, 16 * 1024 * 1024 + 1),
                &mut bytes,
            )?;
            anyhow::ensure!(bytes.len() <= 16 * 1024 * 1024, "plan exceeds 16 MiB");
            let plan: collector_store::SnapshotDuplicatePlan = serde_json::from_slice(&bytes)?;
            store.apply_snapshot_duplicates(&plan, &backup)?;
            println!(
                "Done: {} bytes removed, {} bytes added.",
                plan.saved_bytes, plan.reference_bytes
            );
        }
        Command::SplitCaptures {
            item_id,
            capture_id,
            preserve_release,
            username,
        } => {
            let user_id =
                <Store as collector_app::AuthenticationPort>::user_by_name(&store, &username)?;
            let actor = Principal {
                user_id,
                administrator: true,
                device_id: None,
            };
            let current = <Store as collector_app::Catalog>::item(&store, item_id)?;
            let service = collector_app::CollectionService::new(
                store.clone(),
                Arc::new(collector_modules::Registry::builtins()),
            );
            let context =
                collector_app::CommandContext::new(format!("cli-split-{}", uuid::Uuid::now_v7()))?;
            let result = service.split_item_captures(
                &actor,
                item_id,
                collector_app::SplitItemCaptures {
                    expected_revision: current.revision,
                    capture_ids: capture_id,
                    preserve_release,
                },
                &context,
            )?;
            println!(
                "Moved {} capture(s) from {} to new entry {}.",
                result.moved_captures.len(),
                result.source_item_id,
                result.new_item_id
            );
        }
        Command::Reindex => {
            store.reindex()?;
            println!("Catalog rebuilt.");
        }
        Command::InspectCollectionType { collection_id } => {
            let service = CollectionTypeAdministrationService::new(
                store.clone(),
                Arc::new(collector_modules::Registry::builtins()),
            );
            println!(
                "{}",
                serde_json::to_string_pretty(&service.inspect(collection_id)?)?
            );
        }
        Command::AssignCollectionType {
            collection_id,
            expected_revision,
            module,
        } => {
            let service = CollectionTypeAdministrationService::new(
                store.clone(),
                Arc::new(collector_modules::Registry::builtins()),
            );
            let collection = service.assign(
                collection_id,
                Revision(expected_revision),
                ModuleId(module),
                chrono::Utc::now(),
            )?;
            println!("{}", serde_json::to_string_pretty(&collection)?);
        }
        Command::Pairing => {
            let mut pairing = tls(&config, false)?;
            pairing.server_id = store.server_id()?;
            println!("{}", serde_json::to_string_pretty(&pairing)?);
        }
        Command::Serve => {
            if store.user_count()? == 0 {
                bail!("No accounts; run setup first");
            }
            instructions(&config, &cli.config);
            let mut pairing = tls(&config, false)?;
            pairing.server_id = store.server_id()?;
            let cache_defaults = config.audio_cache.policy();
            let cache_dir = config
                .audio_cache
                .validate(&config.archive, &config.state)?;
            let mut state = AppState::try_new_with_audio_cache(
                store.clone(),
                pairing,
                Arc::new(collector_modules::Registry::builtins()),
                &cache_dir,
                cache_defaults,
            )?;
            let migration = state.migrate_saved_derivatives_on_startup()?;
            if migration.did_work() {
                tracing::info!(
                    captures_updated = migration.captures_updated,
                    files_migrated = migration.files_migrated,
                    files_already_cached = migration.files_already_cached,
                    files_discarded_cache_off = migration.files_discarded_cache_off,
                    files_discarded_over_limit = migration.files_discarded_over_limit,
                    files_discarded_stale = migration.files_discarded_stale,
                    bytes_reclaimed = migration.bytes_reclaimed,
                    jobs_settled = migration.jobs_settled,
                    batches_settled = migration.batches_settled,
                    intents_settled = migration.intents_settled,
                    warnings = migration.warnings.len(),
                    "migrated saved extra formats into conversion cache"
                );
                for warning in &migration.warnings {
                    eprintln!("WARNING: {warning}");
                }
            }
            state.exposure = config.exposure;
            state.inboxes = Arc::new(config.inboxes.clone());
            if config.encoders.flac.is_some() || config.encoders.opus.is_some() {
                tracing::warn!(
                    "encoders.flac and encoders.opus are retired and ignored; audio conversion uses encoders.ffmpeg"
                );
            }
            let ffmpeg_version = probe_ffmpeg(config.encoders.ffmpeg.as_ref());
            state.file_settings = Arc::new(file_settings(
                &config,
                &cli.config,
                ffmpeg_version.as_deref(),
            ));
            let dat_sources = config
                .dat_sources
                .iter()
                .map(|(id, source)| {
                    (
                        id.clone(),
                        LocalDatSource {
                            path: source.path.clone(),
                            system: source.system.clone(),
                            catalog: source.catalog.clone(),
                            byte_domain: source.byte_domain.clone(),
                            byte_domain_version: source.byte_domain_version,
                        },
                    )
                })
                .collect();
            let dat_provider =
                Arc::new(LocalDatProvider::new(dat_sources)?.with_uploads(store.clone()));
            let provider_id = ModuleId(LOCAL_DAT_PROVIDER_ID.into());
            state.service = state
                .service
                .clone()
                .with_streaming_provider(provider_id.clone(), dat_provider.clone())?
                .with_catalog_parser(provider_id, dat_provider.clone())?
                .with_catalog_uploads(store.clone())
                .with_catalog_inspection(Arc::new(collector_providers::StandardCatalogInspector));
            #[cfg(debug_assertions)]
            let accuraterip =
                if let Ok(origin) = std::env::var("JUNK_COLLECTOR_TEST_ACCURATERIP_ORIGIN") {
                    Arc::new(AccurateRipProvider::with_test_origin(
                        "junk-collector-test/0.1",
                        &origin,
                        std::time::Duration::from_secs(5),
                    )?)
                } else {
                    Arc::new(AccurateRipProvider::new("junk-collector/0.1")?)
                };
            #[cfg(not(debug_assertions))]
            let accuraterip = Arc::new(AccurateRipProvider::new("junk-collector/0.1")?);
            let accuraterip_id = ModuleId(ACCURATERIP_PROVIDER_ID.into());
            state.service = state
                .service
                .clone()
                .with_streaming_provider(
                    accuraterip_id.clone(),
                    Arc::new(collector_app::BoundedProviderAdapter(accuraterip.clone())),
                )?
                .with_catalog_parser(accuraterip_id, accuraterip)?;
            if let Some(user_agent) = &config.providers.musicbrainz_user_agent {
                #[cfg(debug_assertions)]
                let musicbrainz =
                    if let Ok(origin) = std::env::var("JUNK_COLLECTOR_TEST_MUSICBRAINZ_ORIGIN") {
                        Arc::new(MusicBrainzProvider::with_test_origin(
                            user_agent,
                            &origin,
                            std::time::Duration::from_secs(5),
                            std::time::Duration::from_millis(1),
                            std::time::Duration::from_secs(60),
                            std::time::Duration::from_secs(10),
                        )?)
                    } else {
                        Arc::new(MusicBrainzProvider::new(user_agent)?)
                    };
                #[cfg(not(debug_assertions))]
                let musicbrainz = Arc::new(MusicBrainzProvider::new(user_agent)?);
                if let Some(key) = config
                    .providers
                    .acoustid_api_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    #[cfg(debug_assertions)]
                    let acoustid =
                        if let Ok(origin) = std::env::var("JUNK_COLLECTOR_TEST_ACOUSTID_ORIGIN") {
                            collector_providers::AcoustIdProvider::with_test_origin(
                                user_agent, key, &origin,
                            )?
                        } else {
                            collector_providers::AcoustIdProvider::new(user_agent, key)?
                        };
                    #[cfg(not(debug_assertions))]
                    let acoustid = collector_providers::AcoustIdProvider::new(user_agent, key)?;
                    let acoustid = Arc::new(acoustid);
                    state.service = state
                        .service
                        .clone()
                        .with_acoustid_submitter(acoustid.clone())
                        .with_streaming_provider(
                            ModuleId(collector_modules::music::ACOUSTID_PROVIDER_ID.into()),
                            Arc::new(collector_app::BoundedProviderAdapter(acoustid)),
                        )?;
                }
                let musicbrainz_id =
                    ModuleId(collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into());
                state.service = state
                    .service
                    .clone()
                    .with_streaming_provider(
                        musicbrainz_id.clone(),
                        Arc::new(collector_app::BoundedProviderAdapter(musicbrainz.clone())),
                    )?
                    .with_catalog_parser(musicbrainz_id, musicbrainz.clone())?
                    .with_musicbrainz_edition_lookup(musicbrainz);

                #[cfg(debug_assertions)]
                let cover_art =
                    if let Ok(origin) = std::env::var("JUNK_COLLECTOR_TEST_COVER_ART_ORIGIN") {
                        Arc::new(CoverArtArchiveProvider::with_test_origins(
                            user_agent,
                            &origin,
                            &[origin.as_str()],
                            std::time::Duration::from_secs(5),
                        )?)
                    } else {
                        Arc::new(CoverArtArchiveProvider::new(user_agent)?)
                    };
                #[cfg(not(debug_assertions))]
                let cover_art = Arc::new(CoverArtArchiveProvider::new(user_agent)?);
                let cover_art_id =
                    ModuleId(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID.into());
                state.service = state
                    .service
                    .clone()
                    .with_streaming_provider(cover_art_id.clone(), cover_art.clone())?
                    .with_catalog_parser(cover_art_id, cover_art.clone())?
                    .with_artwork_source(cover_art);
            }
            if let Some(discogs_token) = config
                .providers
                .discogs_token
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let discogs_ua = config
                    .providers
                    .musicbrainz_user_agent
                    .as_deref()
                    .unwrap_or(concat!("junk-collector/", env!("CARGO_PKG_VERSION")));
                let discogs_token = Some(discogs_token);
                #[cfg(debug_assertions)]
                let discogs =
                    if let Ok(origin) = std::env::var("JUNK_COLLECTOR_TEST_DISCOGS_ORIGIN") {
                        Arc::new(collector_providers::DiscogsProvider::with_test_origin(
                            discogs_ua,
                            discogs_token,
                            &origin,
                            std::time::Duration::from_secs(5),
                            std::time::Duration::from_millis(1),
                        )?)
                    } else {
                        Arc::new(collector_providers::DiscogsProvider::new(
                            discogs_ua,
                            discogs_token,
                        )?)
                    };
                #[cfg(not(debug_assertions))]
                let discogs = Arc::new(collector_providers::DiscogsProvider::new(
                    discogs_ua,
                    discogs_token,
                )?);
                let discogs_id = ModuleId(collector_modules::music::DISCOGS_PROVIDER_ID.into());
                state.service = state
                    .service
                    .clone()
                    .with_streaming_provider(
                        discogs_id.clone(),
                        Arc::new(collector_app::BoundedProviderAdapter(discogs.clone())),
                    )?
                    .with_catalog_parser(discogs_id, discogs)?;
            }
            state.catalog_sources = Arc::new(
                dat_provider
                    .configured_sources()
                    .map(|(id, source)| collector_server::CatalogSourceView {
                        id: id.into(),
                        system: source.system.clone(),
                        catalog: source.catalog.clone(),
                        byte_domain: source.byte_domain.clone(),
                        byte_domain_version: source.byte_domain_version,
                    })
                    .collect(),
            );
            state.multi_user = config.multi_user;
            state.backup_reminder = config.backup_reminder.clone();
            state.allowed_origins = Arc::new(config.allowed_origins.clone());
            state.passkeys = passkeys
                .take()
                .expect("serve validates passkey configuration before opening storage");
            if let Some(path) = std::env::var_os("COLLECTOR_MAIL_PROFILES") {
                let mut provider = collector_providers::mail::ProtonMailProvider::load(
                    std::path::Path::new(&path),
                )
                .map_err(|error| anyhow::anyhow!("Mail profile setup failed: {error}"))?;
                if let Some(directory) = std::env::var_os("COLLECTOR_MAIL_SETUP_DIRECTORY") {
                    let status = std::env::var_os("COLLECTOR_BRIDGE_STATUS").ok_or_else(|| {
                        anyhow::anyhow!("COLLECTOR_BRIDGE_STATUS is required with mail setup")
                    })?;
                    provider = provider
                        .with_setup(
                            std::path::Path::new(&directory),
                            std::path::Path::new(&status),
                        )
                        .map_err(|error| {
                            anyhow::anyhow!("Mail setup initialization failed: {error}")
                        })?;
                }
                let provider = Arc::new(provider);
                state.service = state
                    .service
                    .clone()
                    .with_mail_intake(store.clone(), provider.clone())
                    .with_mail_setup(provider);
            }
            let _job_runtime = collector_server::start_job_workers(state.clone())?;
            let _local_runtime = match config
                .local_playback_bind
                .filter(|_| config.local_playback_enabled)
            {
                Some(bind) => {
                    Some(collector_server::local_playback::start(&mut state, bind).await?)
                }
                None => None,
            };
            state.live_audio_ffmpeg = config
                .encoders
                .ffmpeg
                .clone()
                .unwrap_or_else(|| "ffmpeg".into());
            state.remote_media_allowed = config.remote_media_allowed;
            state.remote_media = config.remote_media.clone().map(Arc::new);
            let _media_authority = match &config.remote_media {
                Some(remote) => {
                    Some(collector_server::remote_media::start(state.clone(), remote).await?)
                }
                None => None,
            };
            state.direct_media = false;
            let public = router(state.clone());
            state.direct_media = true;
            let lan = router(state.clone());
            state.ingress = Ingress::Private;
            let private = router(state.clone());
            let private_tls = router(state);
            let public_listener = tokio::net::TcpListener::bind(config.public_bind)
                .await
                .context("public listener")?;
            let private_listener = tokio::net::TcpListener::bind(config.private_bind)
                .await
                .context("private listener")?;
            let tls_config = axum_server::tls_rustls::RustlsConfig::from_pem_file(
                config.state.join("tls/cert.pem"),
                config.state.join("tls/key.pem"),
            )
            .await?;
            tracing::info!(public=%config.public_bind,private=%config.private_bind,lan=%config.lan_bind,"listening");
            let private_tls_config = tls_config.clone();
            let private_tls_server = async {
                match config.private_tls_bind {
                    Some(address) => {
                        axum_server::bind_rustls(address, private_tls_config)
                            .serve(private_tls.into_make_service_with_connect_info::<SocketAddr>())
                            .await
                    }
                    None => std::future::pending::<std::io::Result<()>>().await,
                }
            };
            tokio::select! {
                result=axum::serve(public_listener,public.into_make_service_with_connect_info::<SocketAddr>())=>{result?;},
                result=axum::serve(private_listener,private.into_make_service_with_connect_info::<SocketAddr>())=>{result?;},
                result=axum_server::bind_rustls(config.lan_bind,tls_config).serve(lan.into_make_service_with_connect_info::<SocketAddr>())=>{result?;},
                result=private_tls_server=>{result?;},
                result=shutdown_signal()=>{result?; tracing::info!("shutting down");}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_file_settings_say_whether_secrets_are_set_without_showing_them() {
        let mut config = Config::default();
        config.providers.acoustid_api_key = Some("secret-acoustid-key".into());
        config.providers.musicbrainz_user_agent =
            Some("JunkCollector/0.1 (private-contact@example.com)".into());
        config.encoders.ffmpeg = Some("/usr/bin/ffmpeg".into());
        config.inboxes.insert("rips".into(), "/srv/incoming".into());
        let settings = file_settings(
            &config,
            std::path::Path::new("/etc/collector.toml"),
            Some("ffmpeg version 7.0"),
        );
        let shown = serde_json::to_string(&settings).unwrap();
        assert!(!shown.contains("secret-acoustid-key"));
        assert!(!shown.contains("private-contact@example.com"));
        assert!(settings.acoustid_key_set && settings.musicbrainz_contact_set);
        let states: Vec<_> = settings
            .encoders
            .iter()
            .map(|encoder| serde_json::to_value(encoder.state).unwrap())
            .collect();
        assert_eq!(states, ["found"]);
        assert_eq!(settings.inboxes[0].name, "rips");
        // The private management listener is private; the proxy upstream and
        // the direct LAN listener follow public rules.
        let access: Vec<_> = settings
            .listeners
            .iter()
            .map(|listener| {
                (
                    listener.option.as_str(),
                    serde_json::to_value(listener.access).unwrap(),
                )
            })
            .collect();
        assert_eq!(access[0], ("private_bind", "private".into()));
        assert_eq!(access[1], ("public_bind", "public".into()));
        assert_eq!(access[2], ("lan_bind", "public".into()));

        // Existing collector.toml files with retired flac/opus encoder paths still load,
        // and omit those retired fields when re-serialized.
        let legacy_toml = r#"
[encoders]
ffmpeg = "/usr/bin/ffmpeg"
flac = "/usr/bin/flac"
opus = "/usr/bin/opusenc"
"#;
        let parsed: Config = toml::from_str(legacy_toml).unwrap();
        assert_eq!(
            parsed.encoders.ffmpeg,
            Some(PathBuf::from("/usr/bin/ffmpeg"))
        );
        let serialized = toml::to_string(&parsed).unwrap();
        assert!(!serialized.contains("flac"));
        assert!(!serialized.contains("opus"));
    }

    #[test]
    fn audio_cache_path_validation_keeps_cache_outside_archive_and_backup_tree() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("archive");
        let state = root.path().join("state");
        std::fs::create_dir_all(&archive).unwrap();
        std::fs::create_dir_all(&state).unwrap();

        // Default lives at state/audio-cache (excluded by backup.rs).
        let default = AudioCacheFileConfig::default();
        assert_eq!(
            default.validate(&archive, &state).unwrap(),
            state.join(collector_app::DEFAULT_AUDIO_CACHE_DIR)
        );

        // Separate directory outside archive and state is valid.
        let external = AudioCacheFileConfig {
            path: Some(root.path().join("cache")),
            ..Default::default()
        };
        assert!(external.validate(&archive, &state).is_ok());

        // Inside archive or equal to archive/state or custom subdir of state is rejected,
        // including via non-existent `..` segments or dangling symlinks.
        let mut bad_paths = vec![
            archive.clone(),
            archive.join("cache"),
            root.path().join("missing/../archive/cache"),
            root.path().to_path_buf(),
            state.clone(),
            state.join("custom-cache"),
            state.join("audio-cache/../other"),
        ];
        #[cfg(unix)]
        {
            let dangling = root.path().join("dangling-to-archive");
            std::os::unix::fs::symlink(archive.join("uncreated"), &dangling).unwrap();
            bad_paths.push(dangling);
        }
        for bad in bad_paths {
            let cfg = AudioCacheFileConfig {
                path: Some(bad.clone()),
                ..Default::default()
            };
            assert!(cfg.validate(&archive, &state).is_err(), "{}", bad.display());
        }
    }
}
