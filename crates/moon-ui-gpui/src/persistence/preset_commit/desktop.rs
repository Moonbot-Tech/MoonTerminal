//! The journal, the two legacy dock files and both chart address spaces form one desktop.

use super::{Image, Stage, Step, Target, chart_persist, recover};
use crate::{
    Backend,
    persistence::{
        auto_dock_persist::{self, StoredAutoDock},
        chart_persist::ChartTabSpec,
        dock_persist::{self, DockMap},
        window_state_persist,
    },
    window::detached::{self, DetachedSpec},
};
use anyhow::{Result, ensure};
use moon_core::config::{
    DetectViewFile, WindowLayout, is_sealed, parse_toml, paths, preserve_unreadable_config,
    presets::{PresetState, sections::windows::controls},
};

/// Only the serial writer turns the GPUI-free snapshot into files. Charts live alongside
/// these fields so an editor can append its newly allocated Custom sets exactly once.
#[derive(Clone)]
pub(crate) struct Desktop {
    pub docks: DockMap,
    pub detached: Vec<DetachedSpec>,
    pub auto: Option<StoredAutoDock>,
    pub layout: Option<Box<WindowLayout>>,
    pub detects: Option<DetectViewFile>,
}

impl Desktop {
    /// An old journal without a window claim keeps its independent file schedule.
    pub(crate) fn managed(state: &PresetState) -> bool {
        state.groups.values().any(|g| {
            [&g.live_manual, &g.live_auto].into_iter().any(|live| {
                live.window_session
                    .as_ref()
                    .is_some_and(|s| s.claim.is_some() || s.kept_windows.is_some())
            })
        })
    }

    /// Take the precise pre-installation desktop. A new journal marked pending can replay from it.
    pub(crate) fn capture(b: &Backend) -> Self {
        Self {
            docks: b.dock_states.clone(),
            detached: b.detached.clone(),
            auto: (b.auto_dock_dirty && b.auto_dock_automatic_persistence_allowed)
                .then(|| b.auto_dock_topology.clone())
                .flatten(),
            layout: b.layout_dirty.then(|| Box::new(b.layout.clone())),
            detects: b.detects_view_dirty.then(|| b.detects_view.clone()),
        }
    }
}

/// The ordinary picker and the editor use the same validated staging, rollback and restart path.
pub(in crate::persistence) fn save_desktop(
    state: &PresetState,
    desktop: &Desktop,
    charts: &[ChartTabSpec],
) -> Result<()> {
    recover()?;
    window_state_persist::finish_previous()?;
    let journal = Image::capture(
        &paths::presets_state_path(),
        String::from_utf8(state.journal_bytes()?)?,
    )?;
    Stage::capture(journal, None, None, Some(charts), Some(desktop))?
        .attempt(|_| Ok(()), |_| Ok(()))
}

/// The journal and definition are required. A protected sibling is left untouched,
/// while a transient failure reading an unsealed file must still abort the entire stage.
fn member(
    path: std::path::PathBuf,
    encode: impl FnOnce() -> Result<String>,
) -> Result<Option<Image>> {
    if is_sealed(&path) {
        return Ok(None);
    }
    Image::capture(&path, encode()?).map(Some)
}

impl Stage {
    /// A desktop writes empty chart arrays too. Removing the last marker must clear the old file.
    pub(super) fn capture(
        journal: Image,
        definition: Option<Image>,
        library: Option<Image>,
        specs: Option<&[ChartTabSpec]>,
        desktop: Option<&Desktop>,
    ) -> Result<Self> {
        ensure!(
            desktop.is_none() || specs.is_some(),
            "missing chart image for preset desktop"
        );
        let (charts, hosts) = specs
            .map(|list| chart_persist::commit_files(list, desktop.is_some()))
            .transpose()?
            .unwrap_or_default();
        let mut stage = Self {
            journal,
            definition,
            library,
            charts: charts
                .filter(|_| !is_sealed(&paths::charts_path()))
                .map(|s| Image::capture(&paths::charts_path(), s))
                .transpose()?,
            hosts: hosts
                .filter(|_| !is_sealed(&paths::chart_hosts_path()))
                .map(|s| Image::capture(&paths::chart_hosts_path(), s))
                .transpose()?,
            docks: None,
            detached: None,
            auto: None,
            layout: None,
            detects: None,
        };
        if let Some(desktop) = desktop {
            stage.docks = member(paths::docks_path(), || {
                Ok(serde_json::to_string_pretty(&desktop.docks)?)
            })?;
            stage.detached = member(paths::detached_path(), || {
                let detached = detached::deduplicated(desktop.detached.clone());
                Ok(serde_json::to_string_pretty(&detached)?)
            })?;
            if let Some(auto) = &desktop.auto {
                stage.auto = member(paths::auto_dock_path(), || {
                    Ok(auto_dock_persist::serialize(auto)?)
                })?;
            }
            if let Some(layout) = &desktop.layout {
                stage.layout = member(paths::layout_path(), || controls::image(layout))?;
            }
            if let Some(detects) = &desktop.detects {
                stage.detects = member(paths::detects_view_path(), || controls::image(detects))?;
            }
        }
        Ok(stage)
    }

    /// Validate every included sibling before writing. A sealed sibling was never staged
    /// and must remain excluded even if the next process can read it again.
    pub(super) fn add_desktop_files<'a>(&'a self, files: &mut Vec<Target<'a>>) -> Result<()> {
        if let Some(image) = &self.docks {
            serde_json::from_str::<DockMap>(&image.body)?;
            files.push(Target {
                step: Step::Docks,
                path: paths::docks_path(),
                image,
            });
        }
        if let Some(image) = &self.detached {
            serde_json::from_str::<Vec<DetachedSpec>>(&image.body)?;
            files.push(Target {
                step: Step::Detached,
                path: paths::detached_path(),
                image,
            });
        }
        if let Some(image) = &self.auto {
            serde_json::from_str::<StoredAutoDock>(&image.body)?;
            files.push(Target {
                step: Step::Auto,
                path: paths::auto_dock_path(),
                image,
            });
        }
        if let Some(image) = &self.layout {
            parse_toml::<WindowLayout>(&image.body)?;
            files.push(Target {
                step: Step::Layout,
                path: paths::layout_path(),
                image,
            });
        }
        if let Some(image) = &self.detects {
            parse_toml::<DetectViewFile>(&image.body)?;
            files.push(Target {
                step: Step::Detects,
                path: paths::detects_view_path(),
                image,
            });
        }
        Ok(())
    }

    /// On a rollback failure never read one member of a mixed physical pair into the UI.
    pub(super) fn predecessor(&self) -> Option<Desktop> {
        if self.docks.is_none()
            && self.detached.is_none()
            && self.auto.is_none()
            && self.layout.is_none()
            && self.detects.is_none()
        {
            return None;
        }
        let docks = self
            .docks
            .as_ref()
            .map_or_else(dock_persist::load_all, |image| {
                preserve_unreadable_config(&paths::docks_path());
                image
                    .original
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default()
            });
        let detached = self
            .detached
            .as_ref()
            .map_or_else(detached::load_all, |image| {
                preserve_unreadable_config(&paths::detached_path());
                detached::deduplicated(
                    image
                        .original
                        .as_deref()
                        .and_then(|s| serde_json::from_str(s).ok())
                        .unwrap_or_default(),
                )
            });
        let auto = match &self.auto {
            Some(image) => {
                preserve_unreadable_config(&paths::auto_dock_path());
                image
                    .original
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
            }
            None => auto_dock_persist::load().into_startup_state().topology,
        };
        Some(Desktop {
            docks,
            detached,
            auto,
            layout: self.layout.as_ref().map(|image| {
                preserve_unreadable_config(&paths::layout_path());
                Box::new(controls::previous_layout(
                    image.original.as_deref(),
                    moon_core::config::profile_age(),
                ))
            }),
            detects: self.detects.as_ref().map(|image| {
                preserve_unreadable_config(&paths::detects_view_path());
                image
                    .original
                    .as_deref()
                    .and_then(|s| parse_toml(s).ok())
                    .unwrap_or_default()
            }),
        })
    }
}
