//! Artifact lookup, content-type mapping, and Cargo.toml version extraction.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// Determines the appropriate content type based on file extension.
pub(super) fn get_content_type(file_path: &Path) -> &'static str {
    match file_path.extension().and_then(|ext| ext.to_str()) {
        // .tar.gz is gzip too.
        Some("gz") => "application/gzip",
        Some("tar") => "application/x-tar",
        Some("zip") => "application/zip",
        Some("bz2") => "application/x-bzip2",
        Some("xz") => "application/x-xz",
        _ => "application/x-elf",
    }
}

/// Finds the best matching file for the given binary name and target directory.
pub(super) fn find_binary_file(binary_name: &str, target_dir: &str) -> Option<PathBuf> {
    let base_path = PathBuf::from(target_dir);
    let patterns = [
        binary_name.to_string(),
        format!("{binary_name}.tar.gz"),
        format!("{binary_name}.tar.bz2"),
        format!("{binary_name}.tar.xz"),
        format!("{binary_name}.zip"),
        format!("{binary_name}.gz"),
    ];

    for pattern in patterns {
        let candidate_path = base_path.join(&pattern);
        if candidate_path.exists() {
            println!("🔍 Found file: {}", candidate_path.display());
            return Some(candidate_path);
        }
    }

    None
}

/// Reads version from project-specific or workspace `Cargo.toml`.
pub(super) fn read_version_from_cargo_toml(binary_name: &str) -> Result<String, String> {
    let project_cargo_path = format!("./{binary_name}/Cargo.toml");
    let content = match fs::read_to_string(&project_cargo_path) {
        Ok(content) => {
            println!("📋 Reading version from {project_cargo_path}");
            content
        }
        Err(_) => {
            println!("📋 Project-specific Cargo.toml not found, trying workspace Cargo.toml");
            fs::read_to_string("Cargo.toml")
                .map_err(|_| "Failed to read any Cargo.toml".to_string())?
        }
    };

    for line in content.lines() {
        let line = line.trim();
        if line.starts_with("version") || line.starts_with("package.version") {
            let (_, version) = line
                .split_once('=')
                .ok_or_else(|| "Invalid version format in Cargo.toml".to_string())?;
            return Ok(version
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_string());
        }
    }

    Err("Version not found in any Cargo.toml".to_string())
}
