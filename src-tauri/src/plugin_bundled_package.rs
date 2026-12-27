use std::{collections::BTreeMap, sync::Arc};

use dure_app::{
    PluginPackageCatalogSnapshotV2, PluginPackageRegistryErrorV2, PluginResourcePathV2,
};

pub(crate) const BUNDLED_CORE_MANIFEST: &[u8] =
    include_bytes!("../../plugins/core/dure-plugin.json");
pub(crate) const BUNDLED_CORE_WORKFLOWS: &[u8] =
    include_bytes!("../../plugins/core/contributions/workflows.json");

fn resource_path(value: &str) -> PluginResourcePathV2 {
    PluginResourcePathV2::new(value).expect("bundled resource path is static and valid")
}

fn owned(bytes: &'static [u8]) -> Arc<[u8]> {
    Arc::from(bytes)
}

pub(crate) fn bundled_core_contribution_resources() -> BTreeMap<PluginResourcePathV2, Arc<[u8]>> {
    BTreeMap::from([(
        resource_path("./contributions/workflows.json"),
        owned(BUNDLED_CORE_WORKFLOWS),
    )])
}

pub(crate) fn bundled_core_package_snapshot(
) -> Result<PluginPackageCatalogSnapshotV2, PluginPackageRegistryErrorV2> {
    PluginPackageCatalogSnapshotV2::try_new_with_embedded_package(
        owned(BUNDLED_CORE_MANIFEST),
        bundled_core_contribution_resources(),
        BTreeMap::new(),
    )
}

pub(crate) const BUNDLED_CORE_CANDIDATE_ID: &str = "dure.core.bundled";

/// Every package compiled into the app, with the candidate id the catalog
/// reports it under. The catalog registers these as one trusted source.
pub(crate) fn bundled_package_candidates() -> [(
    &'static str,
    Result<PluginPackageCatalogSnapshotV2, PluginPackageRegistryErrorV2>,
); 1] {
    [(BUNDLED_CORE_CANDIDATE_ID, bundled_core_package_snapshot())]
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, fs, path::Path};

    use super::*;

    fn collect_repository_files(
        root: &Path,
        directory: &Path,
        files: &mut BTreeMap<String, Vec<u8>>,
    ) {
        let mut children = fs::read_dir(directory)
            .unwrap_or_else(|error| panic!("read {}: {error}", directory.display()))
            .map(|entry| entry.expect("read bundled package entry").path())
            .collect::<Vec<_>>();
        children.sort();
        for path in children {
            let metadata = fs::symlink_metadata(&path)
                .unwrap_or_else(|error| panic!("inspect {}: {error}", path.display()));
            assert!(
                !metadata.file_type().is_symlink(),
                "bundled package contains a symlink: {}",
                path.display()
            );
            if metadata.is_dir() {
                collect_repository_files(root, &path, files);
                continue;
            }
            assert!(
                metadata.is_file(),
                "bundled package contains a special file: {}",
                path.display()
            );
            let relative = path
                .strip_prefix(root)
                .expect("bundled entry stays below package root")
                .components()
                .map(|component| {
                    component
                        .as_os_str()
                        .to_str()
                        .expect("bundled paths are UTF-8")
                })
                .collect::<Vec<_>>()
                .join("/");
            assert!(
                files
                    .insert(
                        format!("./{relative}"),
                        fs::read(&path).expect("read bundled package file"),
                    )
                    .is_none(),
                "bundled package path was duplicated"
            );
        }
    }

    #[test]
    fn core_inventory_is_the_exact_repository_package_tree() {
        let package_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("src-tauri has a repository parent")
            .join("plugins/core");
        let mut repository_files = BTreeMap::new();
        collect_repository_files(&package_root, &package_root, &mut repository_files);

        let snapshot = bundled_core_package_snapshot().expect("bundled core authority");
        let embedded_files = snapshot
            .embedded_authority()
            .expect("bundled core package has embedded authority")
            .package_files()
            .map(|(path, bytes)| (path.as_str().to_owned(), bytes.to_vec()))
            .collect::<BTreeMap<_, _>>();

        assert_eq!(embedded_files.len(), 2);
        assert_eq!(embedded_files, repository_files);
    }
}
