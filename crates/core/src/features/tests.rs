use super::*;
use std::path::PathBuf;

fn cfg_with(features: &[Feature], folders: bool) -> Config {
    let mut c = Config::default();
    for f in features {
        c.features.set(*f, true);
    }
    if folders {
        c.watch.folders.push(PathBuf::from("/data/docs"));
    }
    c
}

#[test]
fn keys_are_unique_and_roundtrip() {
    let mut seen = BTreeSet::new();
    for f in Feature::ALL {
        assert!(seen.insert(f.key()), "duplicate key {}", f.key());
        assert_eq!(Feature::from_key(f.key()), Some(f));
    }
    assert_eq!(Feature::from_key("nonsense"), None);
}

#[test]
fn all_list_has_every_variant_once() {
    assert_eq!(Feature::ALL.iter().collect::<BTreeSet<_>>().len(), 26);
}

#[test]
fn files_needs_a_folder() {
    let c = cfg_with(&[], false);
    assert_eq!(
        can_enable(Feature::Files, &c, SessionKind::X11),
        Err(Reason::NoFolders)
    );
    let c = cfg_with(&[], true);
    assert_eq!(can_enable(Feature::Files, &c, SessionKind::X11), Ok(()));
}

#[test]
fn x11_features_per_session() {
    let c = cfg_with(&[], false);
    for f in [Feature::ActiveWindow, Feature::Idle, Feature::Apps] {
        assert_eq!(can_enable(f, &c, SessionKind::X11), Ok(()));
        assert_eq!(
            can_enable(f, &c, SessionKind::Wayland),
            Err(Reason::NotSupportedWayland)
        );
        assert_eq!(can_enable(f, &c, SessionKind::Unknown), Err(Reason::NoX11));
    }
}

#[test]
fn session_detection_wayland_wins_even_with_display() {
    assert_eq!(
        SessionKind::from_parts("wayland", true),
        SessionKind::Wayland
    );
    assert_eq!(
        SessionKind::from_parts("wayland", false),
        SessionKind::Wayland
    );
    assert_eq!(SessionKind::from_parts("x11", true), SessionKind::X11);
    assert_eq!(SessionKind::from_parts("", true), SessionKind::X11);
    assert_eq!(SessionKind::from_parts("x11", false), SessionKind::Unknown);
    assert_eq!(SessionKind::from_parts("tty", true), SessionKind::Unknown);
}

#[test]
fn all_dependencies_branch() {
    let c = cfg_with(&[], true);
    assert_eq!(
        can_enable(Feature::MoveDetection, &c, SessionKind::X11),
        Err(Reason::NeedFeature(Feature::Files))
    );
    let c = cfg_with(&[Feature::Files], true);
    assert_eq!(
        can_enable(Feature::MoveDetection, &c, SessionKind::X11),
        Ok(())
    );
    assert_eq!(
        can_enable(Feature::DeletionLog, &c, SessionKind::X11),
        Ok(())
    );
    assert_eq!(
        can_enable(Feature::SearchContent, &c, SessionKind::X11),
        Ok(())
    );
}

#[test]
fn suggestions_need_both_files_and_move_detection() {
    let c = cfg_with(&[Feature::Files], true);
    assert_eq!(
        can_enable(Feature::Suggestions, &c, SessionKind::X11),
        Err(Reason::NeedFeature(Feature::MoveDetection))
    );
    let c = cfg_with(&[Feature::Files, Feature::MoveDetection], true);
    assert_eq!(
        can_enable(Feature::Suggestions, &c, SessionKind::X11),
        Ok(())
    );
}

#[test]
fn any_of_dependency() {
    let c = cfg_with(&[], false);
    assert!(matches!(
        can_enable(Feature::DailySummary, &c, SessionKind::X11),
        Err(Reason::NeedAnyOf(_))
    ));
    for f in [
        Feature::Files,
        Feature::ActiveWindow,
        Feature::Apps,
        Feature::SystemEvents,
    ] {
        let c = cfg_with(&[f], true);
        assert_eq!(
            can_enable(Feature::DailySummary, &c, SessionKind::X11),
            Ok(()),
            "{f:?}"
        );
    }
    let c = cfg_with(&[Feature::ActiveWindow], false);
    assert_eq!(can_enable(Feature::AppStats, &c, SessionKind::X11), Ok(()));
    let c = cfg_with(&[Feature::SystemEvents], false);
    assert!(can_enable(Feature::AppStats, &c, SessionKind::X11).is_err());
}

#[test]
fn chains_of_dependencies() {
    let c = cfg_with(&[Feature::ActiveWindow], false);
    assert_eq!(
        can_enable(Feature::HideTitles, &c, SessionKind::X11),
        Ok(())
    );
    assert_eq!(
        can_enable(Feature::TimeTracking, &c, SessionKind::X11),
        Err(Reason::NeedFeature(Feature::Sessions))
    );
    let c = cfg_with(&[Feature::ActiveWindow, Feature::Sessions], false);
    assert_eq!(
        can_enable(Feature::TimeTracking, &c, SessionKind::X11),
        Ok(())
    );
    assert_eq!(
        can_enable(Feature::ObsidianExport, &c, SessionKind::X11),
        Err(Reason::NeedFeature(Feature::DailySummary))
    );
}

#[test]
fn notifications_and_anomaly_alerts() {
    let c = cfg_with(&[Feature::Files, Feature::Apps], true);
    assert_eq!(
        can_enable(Feature::AnomalyAlerts, &c, SessionKind::X11),
        Ok(())
    );
    assert!(matches!(
        can_enable(Feature::Notifications, &c, SessionKind::X11),
        Err(Reason::NeedAnyOf(_))
    ));
    let mut c = c;
    c.features.set(Feature::AnomalyAlerts, true);
    assert_eq!(
        can_enable(Feature::Notifications, &c, SessionKind::X11),
        Ok(())
    );
    let c = cfg_with(&[Feature::Files], true);
    assert_eq!(
        can_enable(Feature::AnomalyAlerts, &c, SessionKind::X11),
        Err(Reason::NeedFeature(Feature::Apps))
    );
}

#[test]
fn independent_features_always_allowed() {
    let c = cfg_with(&[], false);
    for f in [
        Feature::SystemEvents,
        Feature::Backup,
        Feature::AutoCleanup,
        Feature::Autostart,
        Feature::LowPriorityMode,
        Feature::DbMaintenance,
    ] {
        assert_eq!(can_enable(f, &c, SessionKind::Wayland), Ok(()), "{f:?}");
    }
}

#[test]
fn cascade_lists_dependents_transitively() {
    let c = cfg_with(
        &[
            Feature::ActiveWindow,
            Feature::Sessions,
            Feature::TimeTracking,
            Feature::HideTitles,
            Feature::Autostart,
        ],
        false,
    );
    let mut off = cascade_disable(&c, Feature::ActiveWindow, SessionKind::X11);
    off.sort();
    let mut expected = vec![
        Feature::Sessions,
        Feature::TimeTracking,
        Feature::HideTitles,
    ];
    expected.sort();
    assert_eq!(off, expected);
}

#[test]
fn cascade_keeps_feature_with_alternative_any_of() {
    let c = cfg_with(
        &[Feature::Files, Feature::ActiveWindow, Feature::DailySummary],
        true,
    );
    assert!(cascade_disable(&c, Feature::Files, SessionKind::X11)
        .iter()
        .all(|f| *f != Feature::DailySummary));
}

#[test]
fn normalize_removes_dangling_features_and_reports_them() {
    let mut c = cfg_with(
        &[
            Feature::MoveDetection,
            Feature::ActiveWindow,
            Feature::Autostart,
        ],
        false,
    );
    let removed = normalize(&mut c, SessionKind::Wayland);
    let names: BTreeSet<_> = removed.iter().map(|(f, _)| *f).collect();
    assert!(names.contains(&Feature::MoveDetection));
    assert!(names.contains(&Feature::ActiveWindow));
    assert!(c.features.contains(Feature::Autostart));
    assert!(!c.features.contains(Feature::MoveDetection));
}

#[test]
fn normalize_leaves_consistent_config_untouched() {
    let mut c = cfg_with(
        &[Feature::Files, Feature::MoveDetection, Feature::DeletionLog],
        true,
    );
    let before = c.clone();
    assert!(normalize(&mut c, SessionKind::X11).is_empty());
    assert_eq!(c, before);
}

#[test]
fn feature_set_toml_roundtrip_lists_every_key() {
    let c = cfg_with(&[Feature::Files], true);
    let text = toml::to_string(&c).unwrap();
    for f in Feature::ALL {
        assert!(
            text.contains(&format!("{} =", f.key())),
            "missing {}",
            f.key()
        );
    }
    let back: Config = toml::from_str(&text).unwrap();
    assert_eq!(back.features, c.features);
}
