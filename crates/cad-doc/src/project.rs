use std::ffi::OsString;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use cad_feature::{ParamTable, PartTree};
use cad_types::{DocError, PartId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Current `.scadproj` schema version string.
pub const PROJECT_FORMAT_VERSION: &str = "1.0";
/// Canonical internal linear unit persisted in `.scadproj` files.
pub const PROJECT_LENGTH_UNIT: &str = "mm";
/// Canonical display angular unit persisted in `.scadproj` files.
pub const PROJECT_ANGLE_UNIT: &str = "deg";

/// Serializable `.scadproj` project document payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProjectFile {
    pub version: String,
    pub doc_name: String,
    pub length_unit: String,
    pub angle_unit: String,
    pub params: ParamTable,
    pub part: PartTree,
}

impl Default for ProjectFile {
    fn default() -> Self {
        Self::new("Untitled")
    }
}

impl ProjectFile {
    /// Creates an empty project document with canonical metadata and a fresh [`PartId`].
    pub fn new(doc_name: impl Into<String>) -> Self {
        let name = doc_name.into();
        Self {
            version: PROJECT_FORMAT_VERSION.to_string(),
            doc_name: name.clone(),
            length_unit: PROJECT_LENGTH_UNIT.to_string(),
            angle_unit: PROJECT_ANGLE_UNIT.to_string(),
            params: ParamTable::default(),
            part: PartTree {
                part_id: PartId::new_v4(),
                name,
                features: Vec::new(),
                rollback_cursor: None,
            },
        }
    }
}

/// Saves `project` atomically via `<target>.tmp.<pid>` + rename.
///
/// If `path` has extension `.json` (case-insensitive), it writes that file directly;
/// otherwise `path` is treated as a `.scadproj` directory and writes `path.join("project.json")`.
/// Returns the path of the written JSON file.
pub fn save_project(path: &Path, project: &ProjectFile) -> Result<PathBuf, DocError> {
    let is_json = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
    let target_path = if is_json {
        path.to_path_buf()
    } else {
        path.join("project.json")
    };

    if let Some(parent) = target_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| {
            DocError::IoError(format!(
                "failed to create project directory '{}': {e}",
                parent.display()
            ))
        })?;
    }

    let bytes = serde_json::to_vec_pretty(project)
        .map_err(|e| DocError::InvalidInput(format!("failed to serialize project: {e}")))?;

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = append_path_suffix(&target_path, &format!(".tmp.{pid}.{seq}"));
    {
        let mut file = File::create(&tmp_path).map_err(|e| {
            DocError::IoError(format!(
                "failed to create temporary project file '{}': {e}",
                tmp_path.display()
            ))
        })?;
        if let Err(e) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&tmp_path);
            return Err(DocError::IoError(format!(
                "failed to write temporary project file '{}': {e}",
                tmp_path.display()
            )));
        }
    }

    if let Err(rename_err) = std::fs::rename(&tmp_path, &target_path) {
        if target_path.exists() {
            let bak_path = append_path_suffix(&target_path, &format!(".bak.{pid}.{seq}"));
            let _ = std::fs::remove_file(&bak_path);
            match std::fs::rename(&target_path, &bak_path) {
                Ok(()) => match std::fs::rename(&tmp_path, &target_path) {
                    Ok(()) => {
                        let _ = std::fs::remove_file(&bak_path);
                    }
                    Err(err2) => {
                        let _ = std::fs::rename(&bak_path, &target_path);
                        let _ = std::fs::remove_file(&tmp_path);
                        return Err(DocError::IoError(format!(
                            "failed to replace project file '{}': {err2}",
                            target_path.display()
                        )));
                    }
                },
                Err(_) => {
                    let _ = std::fs::remove_file(&tmp_path);
                    return Err(DocError::IoError(format!(
                        "failed to rename project file '{}' into place: {rename_err}",
                        target_path.display()
                    )));
                }
            }
        } else {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(DocError::IoError(format!(
                "failed to rename temporary project file '{}': {rename_err}",
                target_path.display()
            )));
        }
    }

    Ok(target_path)
}

/// Loads a [`ProjectFile`] from a `.scadproj` directory (`path/project.json`) or a JSON file.
pub fn load_project(path: &Path) -> Result<ProjectFile, DocError> {
    let file_path = if path.is_dir() {
        path.join("project.json")
    } else {
        path.to_path_buf()
    };

    let text = std::fs::read_to_string(&file_path).map_err(|e| {
        DocError::IoError(format!(
            "failed to read project file '{}': {e}",
            file_path.display()
        ))
    })?;
    let project: ProjectFile = serde_json::from_str(&text).map_err(|e| {
        DocError::InvalidInput(format!(
            "failed to parse project file '{}': {e}",
            file_path.display()
        ))
    })?;
    if project.version.trim().is_empty() {
        return Err(DocError::InvalidInput(format!(
            "project file '{}' has empty version",
            file_path.display()
        )));
    }
    Ok(project)
}

fn append_path_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = OsString::from(path.as_os_str());
    os.push(suffix);
    PathBuf::from(os)
}
