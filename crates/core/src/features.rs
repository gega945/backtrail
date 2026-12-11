use std::collections::BTreeSet;
use std::fmt;

use serde::de::{Deserializer, MapAccess, Visitor};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};

use crate::config::Config;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Feature {
    Files,
    MoveDetection,
    ActiveWindow,
    Idle,
    Apps,
    SystemEvents,
    SearchContent,
    DeletionLog,
    Suggestions,
    DailySummary,
    WeeklyReport,
    TimeTracking,
    Heatmap,
    AppStats,
    Sessions,
    ObsidianExport,
    Export,
    Backup,
    Notifications,
    AiQuestions,
    AutoCleanup,
    AnomalyAlerts,
    Autostart,
    LowPriorityMode,
    DbMaintenance,
    HideTitles,
}

impl Feature {
    pub const ALL: [Feature; 26] = [
        Feature::Files,
        Feature::MoveDetection,
        Feature::ActiveWindow,
        Feature::Idle,
        Feature::Apps,
        Feature::SystemEvents,
        Feature::SearchContent,
        Feature::DeletionLog,
        Feature::Suggestions,
        Feature::DailySummary,
        Feature::WeeklyReport,
        Feature::TimeTracking,
        Feature::Heatmap,
        Feature::AppStats,
        Feature::Sessions,
        Feature::ObsidianExport,
        Feature::Export,
        Feature::Backup,
        Feature::Notifications,
        Feature::AiQuestions,
        Feature::AutoCleanup,
        Feature::AnomalyAlerts,
        Feature::Autostart,
        Feature::LowPriorityMode,
        Feature::DbMaintenance,
        Feature::HideTitles,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Feature::Files => "files",
            Feature::MoveDetection => "move_detection",
            Feature::ActiveWindow => "active_window",
            Feature::Idle => "idle",
            Feature::Apps => "apps",
            Feature::SystemEvents => "system_events",
            Feature::SearchContent => "search_content",
            Feature::DeletionLog => "deletion_log",
            Feature::Suggestions => "suggestions",
            Feature::DailySummary => "daily_summary",
            Feature::WeeklyReport => "weekly_report",
            Feature::TimeTracking => "time_tracking",
            Feature::Heatmap => "heatmap",
            Feature::AppStats => "app_stats",
            Feature::Sessions => "sessions",
            Feature::ObsidianExport => "obsidian_export",
            Feature::Export => "export",
            Feature::Backup => "backup",
            Feature::Notifications => "notifications",
            Feature::AiQuestions => "ai_questions",
            Feature::AutoCleanup => "auto_cleanup",
            Feature::AnomalyAlerts => "anomaly_alerts",
            Feature::Autostart => "autostart",
            Feature::LowPriorityMode => "low_priority_mode",
            Feature::DbMaintenance => "db_maintenance",
            Feature::HideTitles => "hide_titles",
        }
    }

    pub fn from_key(key: &str) -> Option<Feature> {
        Feature::ALL.into_iter().find(|f| f.key() == key)
    }

    pub fn requirement(self) -> Requirement {
        use Feature::*;
        use Requirement::*;
        match self {
            Files => Folders,
            MoveDetection | SearchContent | DeletionLog => All(&[Files]),
            ActiveWindow | Idle | Apps => X11,
            Suggestions => All(&[Files, MoveDetection]),
            DailySummary | WeeklyReport | Heatmap | Export | AiQuestions => {
                Any(&[Files, ActiveWindow, Apps, SystemEvents])
            }
            TimeTracking => All(&[Sessions]),
            AppStats => Any(&[ActiveWindow, Apps]),
            Sessions | HideTitles => All(&[ActiveWindow]),
            ObsidianExport => All(&[DailySummary]),
            Notifications => Any(&[Suggestions, DailySummary, AnomalyAlerts]),
            AnomalyAlerts => All(&[Files, Apps]),
            SystemEvents | Backup | AutoCleanup | Autostart | LowPriorityMode | DbMaintenance => {
                Nothing
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Requirement {
    Nothing,
    Folders,
    X11,
    All(&'static [Feature]),
    Any(&'static [Feature]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    X11,
    Wayland,
    Unknown,
}

impl SessionKind {
    pub fn detect() -> Self {
        let kind = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
        let has_display = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
        Self::from_parts(&kind, has_display)
    }

    pub fn from_parts(session_type: &str, has_display: bool) -> Self {
        match session_type {
            "wayland" => SessionKind::Wayland,
            "x11" | "" if has_display => SessionKind::X11,
            _ => SessionKind::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    NeedFeature(Feature),
    NeedAnyOf(Vec<Feature>),
    NoFolders,
    NotSupportedWayland,
    NoX11,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeatureSet(BTreeSet<Feature>);

impl FeatureSet {
    pub fn contains(&self, f: Feature) -> bool {
        self.0.contains(&f)
    }

    pub fn set(&mut self, f: Feature, on: bool) {
        if on {
            self.0.insert(f);
        } else {
            self.0.remove(&f);
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = Feature> + '_ {
        self.0.iter().copied()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Serialize for FeatureSet {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(Feature::ALL.len()))?;
        for f in Feature::ALL {
            map.serialize_entry(f.key(), &self.contains(f))?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for FeatureSet {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = FeatureSet;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a table of feature keys to booleans")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<FeatureSet, A::Error> {
                let mut set = FeatureSet::default();
                while let Some((key, on)) = m.next_entry::<String, bool>()? {
                    if let Some(f) = Feature::from_key(&key) {
                        set.set(f, on);
                    }
                }
                Ok(set)
            }
        }
        d.deserialize_map(V)
    }
}

pub fn can_enable(f: Feature, config: &Config, session: SessionKind) -> Result<(), Reason> {
    match f.requirement() {
        Requirement::Nothing => Ok(()),
        Requirement::Folders => {
            if config.watch.folders.is_empty() {
                Err(Reason::NoFolders)
            } else {
                Ok(())
            }
        }
        Requirement::X11 => match session {
            SessionKind::X11 => Ok(()),
            SessionKind::Wayland => Err(Reason::NotSupportedWayland),
            SessionKind::Unknown => Err(Reason::NoX11),
        },
        Requirement::All(list) => {
            for dep in list {
                if !config.features.contains(*dep) {
                    return Err(Reason::NeedFeature(*dep));
                }
            }
            Ok(())
        }
        Requirement::Any(list) => {
            if list.iter().any(|d| config.features.contains(*d)) {
                Ok(())
            } else {
                Err(Reason::NeedAnyOf(list.to_vec()))
            }
        }
    }
}

fn prune(config: &mut Config, session: SessionKind) -> Vec<(Feature, Reason)> {
    let mut removed = Vec::new();
    loop {
        let bad = Feature::ALL
            .into_iter()
            .filter(|f| config.features.contains(*f))
            .find_map(|f| can_enable(f, config, session).err().map(|r| (f, r)));
        match bad {
            Some((f, reason)) => {
                config.features.set(f, false);
                removed.push((f, reason));
            }
            None => return removed,
        }
    }
}

pub fn normalize(config: &mut Config, session: SessionKind) -> Vec<(Feature, Reason)> {
    prune(config, session)
}

pub fn cascade_disable(config: &Config, f: Feature, session: SessionKind) -> Vec<Feature> {
    let mut copy = config.clone();
    copy.features.set(f, false);
    prune(&mut copy, session)
        .into_iter()
        .map(|(f, _)| f)
        .collect()
}

#[cfg(test)]
mod tests;
