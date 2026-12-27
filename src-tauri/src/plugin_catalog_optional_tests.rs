#[test]
fn legacy_catalog_does_not_require_beads() {
    let bundled = super::catalog_snapshot_from_registry(super::bundled_plugin_registry());
    assert!(bundled.outcomes.iter().all(|outcome| {
        !matches!(outcome,
            super::DurePluginCatalogOutcomeV2::Available { entry, .. }
                if entry.manifest.id.as_str() == "dure.beads"
                    || entry.manifest.id.as_str() == "dure.github"
        )
    }));
    assert!(super::legacy_catalog_projection(bundled)
        .unwrap()
        .is_empty());

    let registry = super::tests::registry_with_packages(vec![super::tests::settings_only_package(
        "example.tracker",
        "Example tracker",
    )]);
    let snapshot = super::catalog_snapshot_from_registry(&registry);
    let entries = super::legacy_catalog_projection(snapshot).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].manifest.id.as_str(), "example.tracker");
}
