use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn projects_dir() -> PathBuf {
    crate::config::client_dir("CODEBUDDY_CONFIG_DIR", ".codebuddy").join("projects")
}

pub(crate) fn session_files(projects: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(projects) = fs::read_dir(projects) else {
        return files;
    };
    for project in projects.flatten() {
        let Ok(entries) = fs::read_dir(project.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("jsonl") && path.is_file() {
                files.push(path);
            }
        }
    }
    files
}
