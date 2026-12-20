//! Ephemeral session cache, `.crummy` project archives and native save/open dialog helpers.

use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::config::{utc_now, Paths, VERSION};
use crate::jobs::replace_with_retry;

pub fn clear_directory(dir: &Path) -> std::io::Result<()> {
    if dir.exists() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                let _ = fs::remove_dir_all(&path);
            } else {
                let _ = fs::remove_file(&path);
            }
        }
    } else {
        fs::create_dir_all(dir)?;
    }
    Ok(())
}

/// Remove the ephemeral session cache. Only cache-backed directories are
/// touched; explicit legacy output overrides are left alone.
pub fn cleanup_cache(paths: &Paths) {
    if paths.output_is_cache {
        let _ = clear_directory(&paths.output_dir);
    }
    if paths.bg_output_is_cache {
        let _ = clear_directory(&paths.bg_output_dir);
    }
    let refs = paths.cache_root.join("references");
    if refs.is_dir() {
        let _ = fs::remove_dir_all(&refs);
    }
}

/// Clear a workspace's session cache (used by New Project / Open Project).
pub fn reset_workspace_cache(paths: &Paths, kind: &str) -> Result<(), String> {
    match kind {
        "pbr" => clear_directory(&paths.output_dir).map_err(|e| e.to_string()),
        "bg" => clear_directory(&paths.bg_output_dir).map_err(|e| e.to_string()),
        _ => Err("Project kind must be 'pbr' or 'bg'.".to_string()),
    }
}

fn skip_file(name: &str, is_bg: bool) -> bool {
    if name.ends_with(".tmp") || name.ends_with(".zip") {
        return true;
    }
    if is_bg && (name.starts_with('.') || name == "incoming") {
        return true;
    }
    false
}

fn collect_files(root: &Path, dir: &Path, is_bg: bool, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if skip_file(&name, is_bg) {
            continue;
        }
        if path.is_dir() {
            collect_files(root, &path, is_bg, out);
        } else if path.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push((rel.to_string_lossy().replace('\\', "/"), path));
            }
        }
    }
}

fn items_summary(paths: &Paths, kind: &str) -> Vec<String> {
    let (root, is_bg) = if kind == "pbr" {
        (&paths.output_dir, false)
    } else {
        (&paths.bg_output_dir, true)
    };
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut items: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) && !skip_file(&name, is_bg) {
                Some(name)
            } else {
                None
            }
        })
        .collect();
    items.sort();
    items
}

/// Write the current session for `kind` as a portable `.crummy` project file.
pub fn save_project_archive(
    paths: &Paths,
    kind: &str,
    name: &str,
    dest: &Path,
) -> Result<(), String> {
    if kind != "pbr" && kind != "bg" {
        return Err("Project kind must be 'pbr' or 'bg'.".to_string());
    }
    let is_bg = kind == "bg";
    let (root, prefix) = if is_bg {
        (&paths.bg_output_dir, "cutouts")
    } else {
        (&paths.output_dir, "outputs")
    };
    let project_name = if name.trim().is_empty() {
        if is_bg {
            "Untitled cutout"
        } else {
            "Untitled material"
        }
    } else {
        name.trim()
    };
    let items = items_summary(paths, kind);
    let project = json!({
        "app": "CrummyMaterials",
        "app_version": VERSION,
        "kind": kind,
        "name": project_name,
        "saved_at": utc_now(),
        "items": items,
    });

    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let file_name = dest
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "project.crummy".to_string());
    let tmp = dest.with_file_name(format!("{file_name}.tmp"));
    if tmp.exists() {
        let _ = fs::remove_file(&tmp);
    }
    {
        let file = File::create(&tmp).map_err(|e| e.to_string())?;
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("project.json", options)
            .map_err(|e| e.to_string())?;
        zip.write_all(
            serde_json::to_string_pretty(&project)
                .unwrap_or_default()
                .as_bytes(),
        )
        .map_err(|e| e.to_string())?;
        let mut files = Vec::new();
        collect_files(root, root, is_bg, &mut files);
        files.sort_by(|a, b| a.0.cmp(&b.0));
        for (rel, path) in files {
            let entry = format!("{prefix}/{rel}");
            zip.start_file(entry, options).map_err(|e| e.to_string())?;
            let data = fs::read(&path).map_err(|e| e.to_string())?;
            zip.write_all(&data).map_err(|e| e.to_string())?;
        }
        let file = zip.finish().map_err(|e| e.to_string())?;
        drop(file);
    }
    replace_with_retry(&tmp, dest).map_err(|e| e.to_string())
}

/// Read a `.crummy` project archive, replace the matching workspace cache
/// contents with its files, and return `(kind, name)`.
pub fn read_project_archive(paths: &Paths, source: &Path) -> Result<(String, String), String> {
    let data = fs::read(source).map_err(|e| format!("Could not read project: {e}"))?;
    let mut archive = ZipArchive::new(Cursor::new(data))
        .map_err(|_| "Not a valid .crummy project file.".to_string())?;
    let project_json: Value = {
        let mut entry = archive
            .by_name("project.json")
            .map_err(|_| "The .crummy file has no project.json.".to_string())?;
        let mut text = String::new();
        entry.read_to_string(&mut text).map_err(|e| e.to_string())?;
        serde_json::from_str(&text).map_err(|_| "project.json is invalid.".to_string())?
    };
    let kind = project_json
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if kind != "pbr" && kind != "bg" {
        return Err("Unsupported project kind (expected 'pbr' or 'bg').".to_string());
    }
    let name = project_json
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(if kind == "bg" {
            "Cutout project"
        } else {
            "Material project"
        })
        .to_string();
    let prefix = if kind == "pbr" { "outputs" } else { "cutouts" };
    let target = if kind == "pbr" {
        &paths.output_dir
    } else {
        &paths.bg_output_dir
    };
    clear_directory(target).map_err(|e| e.to_string())?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        let mut comps = rel.components();
        let Some(Component::Normal(first)) = comps.next() else {
            continue;
        };
        if first != prefix {
            continue;
        }
        let rest: PathBuf = comps.collect();
        if rest.as_os_str().is_empty() {
            continue;
        }
        let dest = target.join(&rest);
        if entry.is_dir() {
            fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            fs::write(&dest, bytes).map_err(|e| e.to_string())?;
        }
    }
    Ok((kind, name))
}

pub fn write_bytes_atomic(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "export".to_string());
    let tmp = dest.with_file_name(format!("{name}.tmp"));
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    replace_with_retry(&tmp, dest).map_err(|e| e.to_string())
}

pub fn pick_save_path(
    title: &str,
    default_name: &str,
    filter_name: &str,
    extensions: &[&str],
) -> Option<PathBuf> {
    if std::env::var("CRUMMY_DISABLE_DIALOGS")
        .map(|v| v == "1")
        .unwrap_or(false)
    {
        return None;
    }
    rfd::FileDialog::new()
        .set_title(title)
        .set_file_name(default_name)
        .add_filter(filter_name, extensions)
        .save_file()
}

pub fn pick_open_project() -> Option<PathBuf> {
    if std::env::var("CRUMMY_DISABLE_DIALOGS")
        .map(|v| v == "1")
        .unwrap_or(false)
    {
        return None;
    }
    rfd::FileDialog::new()
        .set_title("Open CrummyMaterials project")
        .add_filter("CrummyMaterials project", &["crummy"])
        .pick_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(tag: &str) -> Paths {
        let root =
            std::env::temp_dir().join(format!("crummy-projects-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let app_data = root.join("appdata");
        let cache_root = app_data.join("cache");
        Paths {
            project_root: None,
            app_data,
            cache_root: cache_root.clone(),
            model_dir: root.join("models"),
            bg_model_dir: root.join("bgmodels"),
            output_dir: cache_root.join("outputs"),
            bg_output_dir: cache_root.join("bg_outputs"),
            output_is_cache: true,
            bg_output_is_cache: true,
        }
    }

    #[test]
    fn project_roundtrip_keeps_sources_and_skips_zips_and_tmp() {
        let paths = temp_paths("pbr");
        let job = paths.output_dir.join("20261220-010203-abcdef");
        fs::create_dir_all(job.join("01_seed-1").join(".source")).unwrap();
        fs::write(job.join("manifest.json"), "{}").unwrap();
        fs::write(
            job.join("01_seed-1").join("T_Material_BaseColor.png"),
            b"png",
        )
        .unwrap();
        fs::write(
            job.join("01_seed-1")
                .join(".source")
                .join("T_Material_BaseColor.png"),
            b"src",
        )
        .unwrap();
        fs::write(job.join("bundle.zip"), b"zip").unwrap();
        fs::write(job.join("temp.tmp"), b"tmp").unwrap();

        let archive = paths.cache_root.join("My Project.crummy");
        save_project_archive(&paths, "pbr", "My Project", &archive).unwrap();
        cleanup_cache(&paths);
        assert!(!job.exists());

        let (kind, name) = read_project_archive(&paths, &archive).unwrap();
        assert_eq!(kind, "pbr");
        assert_eq!(name, "My Project");
        assert_eq!(
            fs::read(job.join("01_seed-1").join("T_Material_BaseColor.png")).unwrap(),
            b"png"
        );
        assert_eq!(
            fs::read(
                job.join("01_seed-1")
                    .join(".source")
                    .join("T_Material_BaseColor.png")
            )
            .unwrap(),
            b"src"
        );
        assert!(!job.join("bundle.zip").exists());
        assert!(!job.join("temp.tmp").exists());
        let _ = fs::remove_dir_all(paths.cache_root.parent().unwrap());
    }

    #[test]
    fn bg_project_roundtrip_skips_hidden_incoming_files() {
        let paths = temp_paths("bg");
        let rid = paths.bg_output_dir.join("20261220-010203-abcd");
        fs::create_dir_all(&rid).unwrap();
        fs::write(rid.join("original.png"), b"orig").unwrap();
        fs::write(rid.join("palette.png"), b"pal").unwrap();
        fs::write(paths.bg_output_dir.join(".incoming-x.png"), b"stage").unwrap();
        let archive = paths.cache_root.join("Cutouts.crummy");
        save_project_archive(&paths, "bg", "Cutouts", &archive).unwrap();
        cleanup_cache(&paths);
        let (kind, name) = read_project_archive(&paths, &archive).unwrap();
        assert_eq!(kind, "bg");
        assert_eq!(name, "Cutouts");
        assert_eq!(fs::read(rid.join("original.png")).unwrap(), b"orig");
        assert!(rid.join("palette.png").is_file());
        assert!(!paths.bg_output_dir.join(".incoming-x.png").exists());
        let _ = fs::remove_dir_all(paths.cache_root.parent().unwrap());
    }
}
