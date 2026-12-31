use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use tracing::{info, warn};

/// Controls how static assets, masterdata DBs, init JSONs, and keys are discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataSourceMode {
    /// Prefer local real folders, then local symlinks, then an explicit `--reference-root`.
    Auto,
    /// Require real non-symlink directories/files in the local workspace root.
    RealStatic,
    /// Explicitly read through symlinks or directly from the reference root without mutating it.
    SymlinkRef,
}

impl DataSourceMode {
    pub fn is_legacy(self) -> bool {
        matches!(self, Self::Auto)
    }

    pub fn ui_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (DEPRECATED)",
            Self::RealStatic => "Configured / local folders",
            Self::SymlinkRef => "Symlink / reference read",
        }
    }
}

impl Default for DataSourceMode {
    fn default() -> Self {
        Self::RealStatic
    }
}

impl fmt::Display for DataSourceMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => write!(f, "auto"),
            Self::RealStatic => write!(f, "real"),
            Self::SymlinkRef => write!(f, "symlink"),
        }
    }
}

impl FromStr for DataSourceMode {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "real" | "real_static" | "static" => Ok(Self::RealStatic),
            "symlink" | "symlink_ref" | "ref" | "reference" => Ok(Self::SymlinkRef),
            other => bail!(
                "invalid data source mode '{}'; expected 'auto', 'real', or 'symlink'",
                other
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    RealDirectory,
    RealFile,
    SymlinkToDirectory,
    SymlinkToFile,
    BrokenSymlink,
    Missing,
}

impl fmt::Display for PathKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RealDirectory => write!(f, "real-dir"),
            Self::RealFile => write!(f, "real-file"),
            Self::SymlinkToDirectory => write!(f, "symlink->dir"),
            Self::SymlinkToFile => write!(f, "symlink->file"),
            Self::BrokenSymlink => write!(f, "broken-symlink"),
            Self::Missing => write!(f, "missing"),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DecisionEntry {
    pub resource: String,
    pub candidate: PathBuf,
    pub kind: PathKind,
    pub link_target: Option<PathBuf>,
    pub accepted: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathResolution {
    pub resource: String,
    pub selected_path: PathBuf,
    pub canonical_path: PathBuf,
    pub kind: PathKind,
    pub read_only_reference: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LocaleRegion {
    Gl,
    Jp,
}

impl fmt::Display for LocaleRegion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Gl => write!(f, "gl"),
            Self::Jp => write!(f, "jp"),
        }
    }
}

/// Controls which regional backend layer is initialized during server startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegionInitMode {
    /// Initialize every detected region and locale (GL en/ko/zh and/or JP ja).
    #[default]
    All,
    /// Initialize only the GL English backend layer (skips ko/zh and JP).
    EnOnly,
    /// Initialize only the JP Japanese backend layer (strictly requires assets/db/jp).
    JpOnly,
}

impl fmt::Display for RegionInitMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::All => write!(f, "all"),
            Self::EnOnly => write!(f, "en"),
            Self::JpOnly => write!(f, "jp"),
        }
    }
}

impl FromStr for RegionInitMode {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "all" | "auto" | "both" => Ok(Self::All),
            "en" | "en_only" | "en-only" | "gl" => Ok(Self::EnOnly),
            "jp" | "jp_only" | "jp-only" | "ja" => Ok(Self::JpOnly),
            other => bail!(
                "invalid region init mode '{}'; expected 'all', 'en', or 'jp'",
                other
            ),
        }
    }
}

impl RegionInitMode {
    pub fn allows_region(self, region: LocaleRegion) -> bool {
        match (self, region) {
            (Self::All, _) => true,
            (Self::EnOnly, LocaleRegion::Gl) => true,
            (Self::EnOnly, LocaleRegion::Jp) => false,
            (Self::JpOnly, LocaleRegion::Gl) => false,
            (Self::JpOnly, LocaleRegion::Jp) => true,
        }
    }

    pub fn languages_for(self, region: LocaleRegion) -> &'static [&'static str] {
        match (self, region) {
            (Self::All, LocaleRegion::Gl) => crate::config::GL_LANGUAGES,
            (Self::All, LocaleRegion::Jp) => crate::config::JP_LANGUAGES,
            (Self::EnOnly, LocaleRegion::Gl) => &["en"],
            (Self::EnOnly, LocaleRegion::Jp) => &[],
            (Self::JpOnly, LocaleRegion::Gl) => &[],
            (Self::JpOnly, LocaleRegion::Jp) => &["ja"],
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ResolvedPaths {
    pub requested_mode: DataSourceMode,
    pub effective_mode: String,
    pub workspace_root: PathBuf,
    pub reference_root: Option<PathBuf>,
    pub static_dir: PathResolution,
    pub assets_db_root: PathResolution,
    pub stages_dir: Option<PathResolution>,
    pub gl_db_dir: Option<PathResolution>,
    pub jp_db_dir: Option<PathResolution>,
    pub server_init_jsons_dir: Option<PathResolution>,
    pub private_key_pem: PathResolution,
    pub public_key_pem: PathResolution,
    pub config_json: PathBuf,
    pub userdata_db: PathBuf,
    pub serverdata_db: PathBuf,
    pub serverstate_db: PathBuf,
    pub daily_theater_custom_db: PathBuf,
    pub backup_dir: PathBuf,
    pub webui_favicon: Option<PathResolution>,
    pub decisions: Vec<DecisionEntry>,
}

pub fn inspect_path(path: &Path) -> (PathKind, Option<PathBuf>) {
    match fs::symlink_metadata(path) {
        Err(_) => (PathKind::Missing, None),
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                let target = fs::read_link(path).ok();
                match fs::metadata(path) {
                    Ok(target_meta) if target_meta.is_dir() => {
                        (PathKind::SymlinkToDirectory, target)
                    }
                    Ok(target_meta) if target_meta.is_file() => (PathKind::SymlinkToFile, target),
                    _ => (PathKind::BrokenSymlink, target),
                }
            } else if meta.is_dir() {
                (PathKind::RealDirectory, None)
            } else {
                (PathKind::RealFile, None)
            }
        }
    }
}

fn is_dir_usable(kind: PathKind) -> bool {
    matches!(kind, PathKind::RealDirectory | PathKind::SymlinkToDirectory)
}

fn is_file_usable(kind: PathKind) -> bool {
    matches!(kind, PathKind::RealFile | PathKind::SymlinkToFile)
}

fn is_symlink_kind(kind: PathKind) -> bool {
    matches!(kind, PathKind::SymlinkToDirectory | PathKind::SymlinkToFile)
}

fn path_traverses_symlink(path: &Path) -> bool {
    let mut cur = PathBuf::new();
    for comp in path.components() {
        cur.push(comp);
        if let Ok(meta) = fs::symlink_metadata(&cur)
            && meta.file_type().is_symlink()
        {
            return true;
        }
    }
    false
}

impl ResolvedPaths {
    pub fn resolve(
        workspace_root: &Path,
        reference_root: Option<&Path>,
        mode: DataSourceMode,
    ) -> Result<Self> {
        let workspace_root = workspace_root.to_path_buf();
        let reference_root_opt = reference_root.map(Path::to_path_buf);
        let fallback_root = reference_root_opt.as_deref();

        let mut decisions = Vec::new();
        if mode == DataSourceMode::Auto {
            warn!(
                "DataSourceMode::Auto path search is deprecated; configure explicit folder locations in Settings -> Data Paths or config.json"
            );
        }

        // Locate config.json first so any explicit path overrides configured in Setup Wizard
        // can be honored before falling back to workspace/reference discovery.
        let config_json = if workspace_root.join("config.json").exists() {
            let p = workspace_root.join("config.json");
            decisions.push(DecisionEntry {
                resource: "config.json".into(),
                candidate: p.clone(),
                kind: inspect_path(&p).0,
                link_target: inspect_path(&p).1,
                accepted: true,
                reason: "using local workspace config.json".into(),
            });
            p
        } else if let Some(ref_root) = fallback_root
            && ref_root.join("config.json").exists()
            && mode != DataSourceMode::RealStatic
        {
            let p = ref_root.join("config.json");
            decisions.push(DecisionEntry {
                resource: "config.json".into(),
                candidate: p.clone(),
                kind: inspect_path(&p).0,
                link_target: inspect_path(&p).1,
                accepted: true,
                reason: "local config.json absent; reading reference config.json".into(),
            });
            p
        } else {
            let p = workspace_root.join("config.json");
            decisions.push(DecisionEntry {
                resource: "config.json".into(),
                candidate: p.clone(),
                kind: PathKind::Missing,
                link_target: None,
                accepted: true,
                reason: "will initialize new workspace config.json with defaults".into(),
            });
            p
        };

        let explicit_paths = crate::config::RuntimeConfig::load_existing(&config_json)
            .map(|c| c.paths)
            .unwrap_or_default();
        let mut used_explicit_override = false;

        let static_dir = if let Some(found) = resolve_explicit_override(
            "static_dir",
            &explicit_paths.static_dir,
            &workspace_root,
            true,
            &mut decisions,
        ) {
            used_explicit_override = true;
            found
        } else {
            resolve_resource(
                "static_dir",
                &workspace_root.join("static"),
                fallback_root.map(|r| r.join("static")).as_deref(),
                mode,
                true,
                &mut decisions,
            )?
        };

        let explicit_gl = resolve_explicit_override(
            "gl_masterdata_dir",
            &explicit_paths.gl_db_dir,
            &workspace_root,
            true,
            &mut decisions,
        );
        let explicit_jp = resolve_explicit_override(
            "jp_masterdata_dir",
            &explicit_paths.jp_db_dir,
            &workspace_root,
            true,
            &mut decisions,
        );
        if explicit_gl.is_some() || explicit_jp.is_some() {
            used_explicit_override = true;
        }

        let assets_db_root = match resolve_resource(
            "assets_db_root",
            &workspace_root.join("assets/db"),
            fallback_root.map(|r| r.join("assets/db")).as_deref(),
            mode,
            true,
            &mut decisions,
        ) {
            Ok(root) => root,
            Err(err) => {
                // Allow explicit GL/JP masterdata folders configured in Setup Wizard even when
                // workspace/assets/db does not exist yet.
                if let Some(derived_from) = explicit_gl.as_ref().or(explicit_jp.as_ref()) {
                    let parent = derived_from
                        .selected_path
                        .parent()
                        .unwrap_or(&derived_from.selected_path)
                        .to_path_buf();
                    let canonical = fs::canonicalize(&parent).unwrap_or_else(|_| parent.clone());
                    let (kind, target) = inspect_path(&parent);
                    let reason = "derived from explicit GL/JP masterdata path in config.json".to_string();
                    decisions.push(DecisionEntry {
                        resource: "assets_db_root".into(),
                        candidate: parent.clone(),
                        kind,
                        link_target: target,
                        accepted: true,
                        reason: reason.clone(),
                    });
                    PathResolution {
                        resource: "assets_db_root".into(),
                        selected_path: parent,
                        canonical_path: canonical,
                        kind,
                        read_only_reference: false,
                        reason,
                    }
                } else {
                    return Err(err);
                }
            }
        };

        let stages_dir = resolve_stages_dir(&workspace_root, fallback_root, mode, &mut decisions);
        let gl_db_dir = explicit_gl.or_else(|| {
            resolve_optional_subdir(
                "gl_masterdata_dir",
                &assets_db_root.selected_path.join("gl"),
                assets_db_root.read_only_reference,
                &mut decisions,
            )
        });
        let jp_db_dir = explicit_jp.or_else(|| {
            resolve_optional_subdir(
                "jp_masterdata_dir",
                &assets_db_root.selected_path.join("jp"),
                assets_db_root.read_only_reference,
                &mut decisions,
            )
        });

        if gl_db_dir.is_none() && jp_db_dir.is_none() {
            bail!(
                "no masterdata locale folder found under {} (expected gl/ and/or jp/)",
                assets_db_root.selected_path.display()
            );
        }

        let server_init_jsons_dir = if let Some(found) = resolve_explicit_override(
            "server_init_jsons",
            &explicit_paths.server_init_jsons_dir,
            &workspace_root,
            true,
            &mut decisions,
        ) {
            used_explicit_override = true;
            Some(found)
        } else {
            let found = resolve_resource(
                "server_init_jsons",
                &workspace_root.join("server init jsons"),
                fallback_root.map(|r| r.join("server init jsons")).as_deref(),
                mode,
                true,
                &mut decisions,
            )
            .ok();
            if found.is_none() {
                decisions.push(DecisionEntry {
                    resource: "server_init_jsons".into(),
                    candidate: workspace_root.join("server init jsons"),
                    kind: PathKind::Missing,
                    link_target: None,
                    accepted: true,
                    reason: "optional override absent; using built-in clean-room defaults".into(),
                });
            }
            found
        };

        let explicit_keys_dir = resolve_override_path(&explicit_paths.keys_dir, &workspace_root);
        let private_key_pem = if let Some(ref kd) = explicit_keys_dir
            && let Some(found) = resolve_explicit_override(
                "privatekey.pem",
                &kd.join("privatekey.pem").to_string_lossy(),
                &workspace_root,
                false,
                &mut decisions,
            )
        {
            used_explicit_override = true;
            found
        } else {
            resolve_resource(
                "privatekey.pem",
                &workspace_root.join("privatekey.pem"),
                fallback_root.map(|r| r.join("privatekey.pem")).as_deref(),
                mode,
                false,
                &mut decisions,
            )?
        };

        let public_key_pem = if let Some(ref kd) = explicit_keys_dir
            && let Some(found) = resolve_explicit_override(
                "publickey.pem",
                &kd.join("publickey.pem").to_string_lossy(),
                &workspace_root,
                false,
                &mut decisions,
            )
        {
            used_explicit_override = true;
            found
        } else {
            resolve_resource(
                "publickey.pem",
                &workspace_root.join("publickey.pem"),
                fallback_root.map(|r| r.join("publickey.pem")).as_deref(),
                mode,
                false,
                &mut decisions,
            )?
        };

        let webui_favicon = resolve_resource(
            "webui_favicon",
            &workspace_root.join("webui/favicon.ico"),
            fallback_root.map(|r| r.join("webui/favicon.ico")).as_deref(),
            mode,
            false,
            &mut decisions,
        )
        .ok();

        let runtime_db_root = if let Some(custom_db_dir) =
            resolve_override_path(&explicit_paths.db_dir, &workspace_root)
        {
            used_explicit_override = true;
            let (kind, link_target) = inspect_path(&custom_db_dir);
            decisions.push(DecisionEntry {
                resource: "runtime_db_dir".into(),
                candidate: custom_db_dir.clone(),
                kind,
                link_target,
                accepted: true,
                reason: "configured runtime database directory in config.json".into(),
            });
            custom_db_dir
        } else {
            workspace_root.clone()
        };

        let any_ref_or_symlink = static_dir.read_only_reference
            || assets_db_root.read_only_reference
            || is_symlink_kind(static_dir.kind)
            || is_symlink_kind(assets_db_root.kind)
            || path_traverses_symlink(&static_dir.selected_path);
        let any_real_local = !static_dir.read_only_reference
            && static_dir.kind == PathKind::RealDirectory
            && !assets_db_root.read_only_reference
            && assets_db_root.kind == PathKind::RealDirectory;

        let effective_mode = match (mode, any_real_local, any_ref_or_symlink) {
            (DataSourceMode::RealStatic, _, _) if used_explicit_override => {
                "configured paths".to_string()
            }
            (DataSourceMode::RealStatic, _, _) => "real-static (strict)".to_string(),
            (DataSourceMode::SymlinkRef, _, _) => "symlink-ref (explicit)".to_string(),
            (DataSourceMode::Auto, true, false) => "auto [DEPRECATED] -> real-static".to_string(),
            (DataSourceMode::Auto, false, true) => "auto [DEPRECATED] -> symlink-ref".to_string(),
            (DataSourceMode::Auto, _, _) => {
                "auto [DEPRECATED] -> hybrid (local + reference)".to_string()
            }
        };

        Ok(Self {
            requested_mode: mode,
            effective_mode,
            userdata_db: runtime_db_root.join("userdata.db"),
            serverdata_db: runtime_db_root.join("serverdata.db"),
            serverstate_db: runtime_db_root.join("serverstate.db"),
            daily_theater_custom_db: runtime_db_root.join("daily_theater_custom.db"),
            backup_dir: runtime_db_root.join("backup"),
            workspace_root,
            reference_root: reference_root_opt,
            static_dir,
            assets_db_root,
            stages_dir,
            gl_db_dir,
            jp_db_dir,
            server_init_jsons_dir,
            private_key_pem,
            public_key_pem,
            config_json,
            webui_favicon,
            decisions,
        })
    }

    pub fn log_verbose_report(&self) {
        info!("================================================================");
        info!(
            requested_mode = %self.requested_mode,
            effective_mode = %self.effective_mode,
            workspace = %self.workspace_root.display(),
            reference_root = %self
                .reference_root
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "<none>".to_string()),
            "Data Source Resolver Decision Report"
        );
        info!("----------------------------------------------------------------");
        for d in &self.decisions {
            let status = if d.accepted { "ACCEPT" } else { "SKIP  " };
            match &d.link_target {
                Some(target) => info!(
                    "[{}] {:<20} | {:<13} | {} -> {} | {}",
                    status,
                    d.resource,
                    d.kind,
                    d.candidate.display(),
                    target.display(),
                    d.reason
                ),
                None => info!(
                    "[{}] {:<20} | {:<13} | {} | {}",
                    status,
                    d.resource,
                    d.kind,
                    d.candidate.display(),
                    d.reason
                ),
            }
        }
        info!("----------------------------------------------------------------");
        info!(
            static_dir = %self.static_dir.canonical_path.display(),
            static_mode = %self.static_dir.kind,
            static_readonly_ref = self.static_dir.read_only_reference,
            "Active static directory"
        );
        info!(
            gl_dir = %self.gl_db_dir.as_ref().map(|p| p.canonical_path.display().to_string()).unwrap_or_else(|| "NOT_PRESENT".into()),
            jp_dir = %self.jp_db_dir.as_ref().map(|p| p.canonical_path.display().to_string()).unwrap_or_else(|| "NOT_PRESENT".into()),
            "Detected masterdata regions"
        );
        if self.jp_db_dir.is_none() {
            warn!(
                "JP masterdata directory (assets/db/jp) is absent; skipping JP locale cleanly instead of crashing"
            );
        }
        info!(
            userdata_db = %self.userdata_db.display(),
            serverdata_db = %self.serverdata_db.display(),
            serverstate_db = %self.serverstate_db.display(),
            backup_dir = %self.backup_dir.display(),
            "Writable runtime state paths (isolated in workspace)"
        );
        info!("================================================================");
    }

    pub fn active_regions(&self) -> Vec<(LocaleRegion, &PathResolution)> {
        let mut out = Vec::new();
        if let Some(gl) = &self.gl_db_dir {
            out.push((LocaleRegion::Gl, gl));
        }
        if let Some(jp) = &self.jp_db_dir {
            out.push((LocaleRegion::Jp, jp));
        }
        out
    }

    pub fn active_regions_for(
        &self,
        region_mode: RegionInitMode,
    ) -> Result<Vec<(LocaleRegion, &PathResolution)>> {
        match region_mode {
            RegionInitMode::All => {
                let regions = self.active_regions();
                if regions.is_empty() {
                    bail!("no masterdata regions available under {}", self.assets_db_root.selected_path.display());
                }
                Ok(regions)
            }
            RegionInitMode::EnOnly => match &self.gl_db_dir {
                Some(gl) => Ok(vec![(LocaleRegion::Gl, gl)]),
                None => bail!(
                    "EN-only backend initialization requested, but GL masterdata directory (assets/db/gl) is missing under {}",
                    self.assets_db_root.selected_path.display()
                ),
            },
            RegionInitMode::JpOnly => match &self.jp_db_dir {
                Some(jp) => Ok(vec![(LocaleRegion::Jp, jp)]),
                None => bail!(
                    "JP-only backend initialization requested, but JP masterdata directory (assets/db/jp) is missing under {}",
                    self.assets_db_root.selected_path.display()
                ),
            },
        }
    }
}

fn resolve_override_path(raw: &str, workspace_root: &Path) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = PathBuf::from(trimmed);
    if path.is_absolute() {
        Some(path)
    } else {
        Some(workspace_root.join(path))
    }
}

fn resolve_explicit_override(
    resource: &str,
    raw: &str,
    workspace_root: &Path,
    expect_dir: bool,
    decisions: &mut Vec<DecisionEntry>,
) -> Option<PathResolution> {
    let candidate = resolve_override_path(raw, workspace_root)?;
    let (kind, link_target) = inspect_path(&candidate);
    let usable = if expect_dir {
        is_dir_usable(kind)
    } else {
        is_file_usable(kind)
    };
    if usable {
        let canonical = fs::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
        let reason = "configured path in config.json".to_string();
        decisions.push(DecisionEntry {
            resource: resource.into(),
            candidate: candidate.clone(),
            kind,
            link_target,
            accepted: true,
            reason: reason.clone(),
        });
        Some(PathResolution {
            resource: resource.into(),
            selected_path: candidate,
            canonical_path: canonical,
            kind,
            read_only_reference: false,
            reason,
        })
    } else {
        decisions.push(DecisionEntry {
            resource: resource.into(),
            candidate,
            kind,
            link_target,
            accepted: false,
            reason: "configured path in config.json is missing or unusable; falling back".into(),
        });
        None
    }
}

fn resolve_stages_dir(
    workspace_root: &Path,
    reference_root: Option<&Path>,
    mode: DataSourceMode,
    decisions: &mut Vec<DecisionEntry>,
) -> Option<PathResolution> {
    let mut candidates: Vec<(PathBuf, bool, &'static str)> = vec![(
        workspace_root.join("assets/stages"),
        false,
        "local workspace assets/stages",
    )];
    if mode != DataSourceMode::RealStatic
        && let Some(ref_root) = reference_root
    {
        candidates.push((
            ref_root.join("assets/stages"),
            true,
            "explicit reference_root assets/stages",
        ));
    }
    for (cand, read_only, label) in candidates {
        let (kind, link_target) = inspect_path(&cand);
        if is_dir_usable(kind) {
            if mode == DataSourceMode::RealStatic && is_symlink_kind(kind) {
                decisions.push(DecisionEntry {
                    resource: "stages_dir".into(),
                    candidate: cand,
                    kind,
                    link_target,
                    accepted: false,
                    reason: "rejected symlink in real-static mode".into(),
                });
                continue;
            }
            let canonical_path = fs::canonicalize(&cand).unwrap_or_else(|_| cand.clone());
            let reason = format!("selected {} ({})", label, canonical_path.display());
            decisions.push(DecisionEntry {
                resource: "stages_dir".into(),
                candidate: cand.clone(),
                kind,
                link_target,
                accepted: true,
                reason: reason.clone(),
            });
            return Some(PathResolution {
                resource: "stages_dir".into(),
                selected_path: cand,
                canonical_path,
                kind,
                reason,
                read_only_reference: read_only,
            });
        }
        decisions.push(DecisionEntry {
            resource: "stages_dir".into(),
            candidate: cand,
            kind,
            link_target,
            accepted: false,
            reason: format!("{} absent", label),
        });
    }
    None
}

fn resolve_optional_subdir(
    resource: &str,
    path: &Path,
    read_only_reference: bool,
    decisions: &mut Vec<DecisionEntry>,
) -> Option<PathResolution> {
    let (kind, target) = inspect_path(path);
    if is_dir_usable(kind) {
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let reason = format!(
            "found usable locale directory ({}{})",
            kind,
            if read_only_reference {
                ", reference-backed"
            } else {
                ""
            }
        );
        decisions.push(DecisionEntry {
            resource: resource.into(),
            candidate: path.to_path_buf(),
            kind,
            link_target: target,
            accepted: true,
            reason: reason.clone(),
        });
        Some(PathResolution {
            resource: resource.into(),
            selected_path: path.to_path_buf(),
            canonical_path: canonical,
            kind,
            read_only_reference,
            reason,
        })
    } else {
        decisions.push(DecisionEntry {
            resource: resource.into(),
            candidate: path.to_path_buf(),
            kind,
            link_target: target,
            accepted: false,
            reason: "optional locale directory not present; will be skipped".into(),
        });
        None
    }
}

fn resolve_resource(
    resource: &str,
    local_candidate: &Path,
    ref_candidate: Option<&Path>,
    mode: DataSourceMode,
    expect_dir: bool,
    decisions: &mut Vec<DecisionEntry>,
) -> Result<PathResolution> {
    let usable = if expect_dir {
        is_dir_usable
    } else {
        is_file_usable
    };

    let (local_kind, local_target) = inspect_path(local_candidate);
    let (ref_kind, ref_target) = ref_candidate
        .map(inspect_path)
        .unwrap_or((PathKind::Missing, None));

    match mode {
        DataSourceMode::RealStatic => {
            let local_is_real = if expect_dir {
                local_kind == PathKind::RealDirectory
            } else {
                local_kind == PathKind::RealFile
            };
            if local_is_real {
                let canonical = fs::canonicalize(local_candidate)
                    .unwrap_or_else(|_| local_candidate.to_path_buf());
                let reason = "real mode: matched local real path".to_string();
                decisions.push(DecisionEntry {
                    resource: resource.into(),
                    candidate: local_candidate.to_path_buf(),
                    kind: local_kind,
                    link_target: local_target,
                    accepted: true,
                    reason: reason.clone(),
                });
                return Ok(PathResolution {
                    resource: resource.into(),
                    selected_path: local_candidate.to_path_buf(),
                    canonical_path: canonical,
                    kind: local_kind,
                    read_only_reference: false,
                    reason,
                });
            }

            decisions.push(DecisionEntry {
                resource: resource.into(),
                candidate: local_candidate.to_path_buf(),
                kind: local_kind,
                link_target: local_target,
                accepted: false,
                reason: "real mode rejects missing or symlinked paths".into(),
            });
            bail!(
                "real-static mode requires local non-symlink {} at {} (found: {})",
                resource,
                local_candidate.display(),
                local_kind
            );
        }

        DataSourceMode::SymlinkRef => {
            if is_symlink_kind(local_kind) && usable(local_kind) {
                let canonical = fs::canonicalize(local_candidate)
                    .unwrap_or_else(|_| local_candidate.to_path_buf());
                let reason = "symlink mode: following local symlink".to_string();
                decisions.push(DecisionEntry {
                    resource: resource.into(),
                    candidate: local_candidate.to_path_buf(),
                    kind: local_kind,
                    link_target: local_target,
                    accepted: true,
                    reason: reason.clone(),
                });
                return Ok(PathResolution {
                    resource: resource.into(),
                    selected_path: local_candidate.to_path_buf(),
                    canonical_path: canonical,
                    kind: local_kind,
                    read_only_reference: true,
                    reason,
                });
            }

            decisions.push(DecisionEntry {
                resource: resource.into(),
                candidate: local_candidate.to_path_buf(),
                kind: local_kind,
                link_target: local_target,
                accepted: false,
                reason: "symlink mode: no local symlink; checking reference root".into(),
            });

            if let Some(ref_path) = ref_candidate
                && usable(ref_kind)
            {
                let canonical =
                    fs::canonicalize(ref_path).unwrap_or_else(|_| ref_path.to_path_buf());
                let traverses = path_traverses_symlink(ref_path);
                let reason = if traverses {
                    "symlink mode: reading via symlinked reference tree".to_string()
                } else {
                    "symlink mode: reading directly from reference root".to_string()
                };
                decisions.push(DecisionEntry {
                    resource: resource.into(),
                    candidate: ref_path.to_path_buf(),
                    kind: ref_kind,
                    link_target: ref_target,
                    accepted: true,
                    reason: reason.clone(),
                });
                return Ok(PathResolution {
                    resource: resource.into(),
                    selected_path: ref_path.to_path_buf(),
                    canonical_path: canonical,
                    kind: ref_kind,
                    read_only_reference: true,
                    reason,
                });
            }

            if let Some(ref_path) = ref_candidate {
                decisions.push(DecisionEntry {
                    resource: resource.into(),
                    candidate: ref_path.to_path_buf(),
                    kind: ref_kind,
                    link_target: ref_target,
                    accepted: false,
                    reason: "symlink mode: reference candidate unavailable".into(),
                });
                bail!(
                    "symlink-ref mode could not resolve {} (checked {} [{}] and {} [{}])",
                    resource,
                    local_candidate.display(),
                    local_kind,
                    ref_path.display(),
                    ref_kind
                );
            }
            bail!(
                "symlink-ref mode could not resolve {} (checked {} [{}]; no --reference-root configured)",
                resource,
                local_candidate.display(),
                local_kind
            );
        }

        DataSourceMode::Auto => {
            if usable(local_kind) {
                let canonical = fs::canonicalize(local_candidate)
                    .unwrap_or_else(|_| local_candidate.to_path_buf());
                let is_link = is_symlink_kind(local_kind);
                let reason = if is_link {
                    "auto mode: selected local symlink".to_string()
                } else {
                    "auto mode: selected local real folder/file".to_string()
                };
                decisions.push(DecisionEntry {
                    resource: resource.into(),
                    candidate: local_candidate.to_path_buf(),
                    kind: local_kind,
                    link_target: local_target,
                    accepted: true,
                    reason: reason.clone(),
                });
                return Ok(PathResolution {
                    resource: resource.into(),
                    selected_path: local_candidate.to_path_buf(),
                    canonical_path: canonical,
                    kind: local_kind,
                    read_only_reference: is_link,
                    reason,
                });
            }

            decisions.push(DecisionEntry {
                resource: resource.into(),
                candidate: local_candidate.to_path_buf(),
                kind: local_kind,
                link_target: local_target,
                accepted: false,
                reason: "auto mode: local path absent/unusable; falling back to reference root"
                    .into(),
            });

            if let Some(ref_path) = ref_candidate
                && usable(ref_kind)
            {
                let canonical =
                    fs::canonicalize(ref_path).unwrap_or_else(|_| ref_path.to_path_buf());
                let reason = "auto mode: resolved via reference fallback (read-only)".to_string();
                decisions.push(DecisionEntry {
                    resource: resource.into(),
                    candidate: ref_path.to_path_buf(),
                    kind: ref_kind,
                    link_target: ref_target,
                    accepted: true,
                    reason: reason.clone(),
                });
                return Ok(PathResolution {
                    resource: resource.into(),
                    selected_path: ref_path.to_path_buf(),
                    canonical_path: canonical,
                    kind: ref_kind,
                    read_only_reference: true,
                    reason,
                });
            }

            if let Some(ref_path) = ref_candidate {
                decisions.push(DecisionEntry {
                    resource: resource.into(),
                    candidate: ref_path.to_path_buf(),
                    kind: ref_kind,
                    link_target: ref_target,
                    accepted: false,
                    reason: "auto mode: reference fallback also unavailable".into(),
                });
                bail!(
                    "auto mode could not locate {} at {} [{}] or {} [{}]",
                    resource,
                    local_candidate.display(),
                    local_kind,
                    ref_path.display(),
                    ref_kind
                );
            }
            bail!(
                "auto mode could not locate {} at {} [{}] (no --reference-root configured)",
                resource,
                local_candidate.display(),
                local_kind
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_and_symlink_modes_resolve_explicit_reference_root() {
        let tmp = std::env::temp_dir().join(format!(
            "idolfestive_ref_mode_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let ws = tmp.join("ws");
        let ext = tmp.join("ext");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(ext.join("static")).unwrap();
        fs::create_dir_all(ext.join("assets/db/gl")).unwrap();
        fs::write(ext.join("privatekey.pem"), "dummy").unwrap();
        fs::write(ext.join("publickey.pem"), "dummy").unwrap();

        let auto_res = ResolvedPaths::resolve(&ws, Some(&ext), DataSourceMode::Auto)
            .expect("auto mode resolves explicit reference root");
        assert!(auto_res.gl_db_dir.is_some());
        assert!(auto_res.static_dir.canonical_path.exists());
        assert!(auto_res.private_key_pem.canonical_path.exists());
        assert!(auto_res.server_init_jsons_dir.is_none());

        let sym_res = ResolvedPaths::resolve(&ws, Some(&ext), DataSourceMode::SymlinkRef)
            .expect("symlink mode resolves explicit reference root");
        assert!(sym_res.static_dir.read_only_reference);

        let real_err = ResolvedPaths::resolve(&ws, Some(&ext), DataSourceMode::RealStatic);
        assert!(real_err.is_err());

        let missing_ref_err = ResolvedPaths::resolve(&ws, None, DataSourceMode::SymlinkRef);
        assert!(missing_ref_err.is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn auto_mode_is_marked_legacy_and_explicit_paths_override_work() {
        assert_eq!(DataSourceMode::default(), DataSourceMode::RealStatic);
        assert!(DataSourceMode::Auto.is_legacy());
        assert!(DataSourceMode::Auto.ui_label().contains("DEPRECATED"));
        assert!(!DataSourceMode::RealStatic.is_legacy());

        // Legacy config JSON without setup fields must still deserialize cleanly.
        let minimal_cfg: crate::config::RuntimeConfig =
            serde_json::from_str("{}").expect("empty config deserializes with defaults");
        assert!(!minimal_cfg.setup_completed);
        assert!(!minimal_cfg.setup_non_monetization_agreed);
        assert!(!minimal_cfg.setup_android_terms_agreed);
        assert!(!minimal_cfg.paths.has_any());

        // Verify explicit paths in config.json resolve even in strict RealStatic mode.
        let tmp = std::env::temp_dir().join(format!(
            "idolfestive_explicit_paths_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let ext = tmp.join("external_bundle");
        fs::create_dir_all(ext.join("static")).unwrap();
        fs::create_dir_all(ext.join("gl")).unwrap();
        fs::create_dir_all(ext.join("jp")).unwrap();
        fs::create_dir_all(ext.join("init_jsons")).unwrap();
        fs::create_dir_all(ext.join("keys")).unwrap();
        fs::create_dir_all(ext.join("dbs")).unwrap();
        fs::write(ext.join("keys/privatekey.pem"), "dummy").unwrap();
        fs::write(ext.join("keys/publickey.pem"), "dummy").unwrap();

        let mut cfg = crate::config::RuntimeConfig::default();
        cfg.paths.db_dir = ext.join("dbs").to_string_lossy().into_owned();
        cfg.paths.static_dir = ext.join("static").to_string_lossy().into_owned();
        cfg.paths.gl_db_dir = ext.join("gl").to_string_lossy().into_owned();
        cfg.paths.jp_db_dir = ext.join("jp").to_string_lossy().into_owned();
        cfg.paths.server_init_jsons_dir = ext.join("init_jsons").to_string_lossy().into_owned();
        cfg.paths.keys_dir = ext.join("keys").to_string_lossy().into_owned();
        cfg.save(&tmp.join("config.json")).unwrap();

        let resolved = ResolvedPaths::resolve(&tmp, None, DataSourceMode::RealStatic)
            .expect("explicit paths resolve cleanly in RealStatic mode");
        assert_eq!(resolved.effective_mode, "configured paths");
        assert_eq!(resolved.userdata_db, ext.join("dbs/userdata.db"));
        assert_eq!(resolved.backup_dir, ext.join("dbs/backup"));
        assert!(resolved.gl_db_dir.is_some());
        assert!(resolved.jp_db_dir.is_some());
        assert!(resolved.server_init_jsons_dir.is_some());

        // Also verify RealStatic resolves cleanly without any server init jsons directory
        // (clean-room built-in defaults are used when server_init_jsons_dir is absent).
        cfg.paths.server_init_jsons_dir.clear();
        cfg.save(&tmp.join("config.json")).unwrap();
        let resolved_no_init = ResolvedPaths::resolve(&tmp, None, DataSourceMode::RealStatic)
            .expect("explicit paths resolve cleanly without server init jsons");
        assert!(resolved_no_init.server_init_jsons_dir.is_none());

        let _ = fs::remove_dir_all(&tmp);
    }
}
