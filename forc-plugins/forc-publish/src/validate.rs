use crate::error::{Error, Result};
use forc_pkg::manifest::{GenericManifestFile, ManifestFile};
use std::path::Path;

/// The name of the dependency that `forc` adds to a manifest that does not declare it.
const STD: &str = "std";

/// Checks the following cases for an early error generation:
///  1. Target dir doesn't contain a Forc.toml
///  2. Target manifest file doesn't contain a version
///  3. Target project's dependencies are not all version based (git or path
///     based dep detection)
pub fn validate_dir(path: &Path) -> Result<()> {
    // Check if Forc.toml exists
    let forc_toml_path = path.join("Forc.toml");
    if !forc_toml_path.exists() {
        return Err(Error::ForcTomlNotFound);
    }

    let manifest_file = ManifestFile::from_file(forc_toml_path)?;

    match manifest_file {
        ManifestFile::Package(package_manifest_file) => {
            // Check if the version exists
            if package_manifest_file.as_ref().project.version.is_none() {
                return Err(Error::MissingVersionField);
            }

            // `forc` adds the `std` dependency itself when the manifest does not declare it. That
            // implicit dependency follows the `forc` version and is not part of the manifest.
            let declares_std = declares_dependency(package_manifest_file.path(), STD);

            // Check if all the dependencies are declared with dep
            for (dep_name, dep) in package_manifest_file
                .as_ref()
                .dependencies
                .iter()
                .flat_map(|deps| deps.iter())
            {
                if dep_name == STD && !declares_std {
                    continue;
                }
                if dep.version().is_none() {
                    return Err(Error::DependencyMissingVersion(dep_name.to_string()));
                }
            }
        }
        ManifestFile::Workspace(_) => {
            return Err(Error::WorkspaceNotSupported);
        }
    }

    Ok(())
}

/// Whether the manifest file at the given path declares a dependency with the given name.
fn declares_dependency(manifest_path: &Path, name: &str) -> bool {
    std::fs::read_to_string(manifest_path)
        .ok()
        .and_then(|contents| contents.parse::<toml::Table>().ok())
        .and_then(|manifest| {
            manifest
                .get("dependencies")
                .and_then(|deps| deps.as_table())
                .map(|deps| deps.contains_key(name))
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod test {
    use super::validate_dir;
    use std::path::PathBuf;

    #[test]
    fn without_version_should_fail() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let tests_path = manifest_dir.join("tests").join("data");

        let no_version_project_test = tests_path.join("without_version");
        let res = validate_dir(&no_version_project_test);

        assert!(res.is_err());
        assert!(res.err().is_some_and(|err| {
            err.to_string() == "missing version field in [project] section of Forc.toml"
        }));
    }

    #[test]
    fn deps_without_version_should_fail() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let tests_path = manifest_dir.join("tests").join("data");

        let no_version_project_test = tests_path.join("deps_without_version");
        let res = validate_dir(&no_version_project_test);

        assert!(res.is_err());
        assert!(res.err().is_some_and(|err| {
            err.to_string() == "dep_a is not a forc.pub dependency, depend on it using version."
        }));
    }

    #[test]
    fn success_without_deps() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let tests_path = manifest_dir.join("tests").join("data");

        let success_without_deps = tests_path.join("success_with_no_deps");
        validate_dir(&success_without_deps).unwrap()
    }

    #[test]
    fn success_with_deps() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let tests_path = manifest_dir.join("tests").join("data");

        let success_without_deps = tests_path.join("success_with_deps");
        validate_dir(&success_without_deps).unwrap()
    }

    fn project_with_manifest(manifest: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Forc.toml"), manifest).unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src").join("lib.sw"), "library;").unwrap();
        dir
    }

    #[test]
    fn success_with_implicit_std() {
        let project = project_with_manifest(
            "[project]\nname = \"test_project\"\nversion = \"0.0.0\"\nentry = \"lib.sw\"\nlicense = \"Apache-2.0\"\n",
        );
        validate_dir(project.path()).unwrap()
    }

    #[test]
    fn declared_std_without_version_should_fail() {
        let project = project_with_manifest(
            "[project]\nname = \"test_project\"\nversion = \"0.0.0\"\nentry = \"lib.sw\"\nlicense = \"Apache-2.0\"\n\n[dependencies]\nstd = { git = \"https://github.com/fuellabs/sway\", tag = \"v0.1.0\" }\n",
        );
        let res = validate_dir(project.path());

        assert!(res.err().is_some_and(|err| {
            err.to_string() == "std is not a forc.pub dependency, depend on it using version."
        }));
    }
}
