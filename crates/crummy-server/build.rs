use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

fn rerun(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
}

fn add_file(zip: &mut ZipWriter<File>, name: &str, path: &Path, options: SimpleFileOptions) {
    rerun(path);
    let data = fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    zip.start_file(name, options)
        .unwrap_or_else(|e| panic!("zip start {name}: {e}"));
    zip.write_all(&data).unwrap();
}

fn parse_quoted(text: &str, key: &str) -> String {
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix(key) {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('=') {
                let rest = rest.trim_start();
                if let Some(rest) = rest.strip_prefix('"') {
                    if let Some(end) = rest.find('"') {
                        return rest[..end].to_string();
                    }
                }
            }
        }
    }
    panic!("could not parse {key}");
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest_dir
        .join("..")
        .join("..")
        .canonicalize()
        .expect("workspace root");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    // Version metadata: app/__init__.py and the Blender manifest must agree.
    let app_init = root.join("app").join("__init__.py");
    rerun(&app_init);
    let version = parse_quoted(&fs::read_to_string(&app_init).unwrap(), "__version__");
    let addon_manifest = root.join("blender_addon").join("blender_manifest.toml");
    rerun(&addon_manifest);
    let addon_version = parse_quoted(&fs::read_to_string(&addon_manifest).unwrap(), "version");
    assert_eq!(
        version, addon_version,
        "app/__init__.py version ({version}) must equal blender_addon/blender_manifest.toml version ({addon_version})"
    );
    println!("cargo:rustc-env=CRUMMY_VERSION={version}");
    println!("cargo:rustc-env=CRUMMY_ADDON_VERSION={addon_version}");
    rerun(&root.join("app").join("static"));

    // Embedded Python worker: isolated protocol script plus the pure-Python
    // engine modules it reuses (all model inference stays in Python).
    let worker_files = [
        ("worker/crummy_worker.py", "crummy_worker.py"),
        ("requirements.txt", "requirements.txt"),
        ("requirements-bg-v2.txt", "requirements-bg-v2.txt"),
        ("app/__init__.py", "app/__init__.py"),
        ("app/config.py", "app/config.py"),
        ("app/engine.py", "app/engine.py"),
        ("app/faithful.py", "app/faithful.py"),
        ("app/postprocess.py", "app/postprocess.py"),
        ("app/bg_removal.py", "app/bg_removal.py"),
        ("app/bg_v2_runner.py", "app/bg_v2_runner.py"),
        ("app/palette.py", "app/palette.py"),
        ("app/jobs.py", "app/jobs.py"),
        ("app/schemas.py", "app/schemas.py"),
    ];
    let worker_zip_path = out_dir.join("worker_bundle.zip");
    {
        let file = File::create(&worker_zip_path).unwrap();
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .unix_permissions(0o644);
        for (src, dst) in worker_files {
            let path = root.join(src);
            rerun(&path);
            add_file(&mut zip, dst, &path, options);
        }
        zip.finish().unwrap();
    }

    // Embedded Blender add-on ZIP (all files under blender_addon/ at archive root).
    let addon_dir = root.join("blender_addon");
    let addon_zip_path = out_dir.join("addon_bundle.zip");
    {
        let file = File::create(&addon_zip_path).unwrap();
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .unix_permissions(0o644);
        let mut files: Vec<PathBuf> = fs::read_dir(&addon_dir)
            .unwrap()
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for path in files {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if name.starts_with('.') || name.ends_with(".pyc") || name.ends_with(".tmp") {
                continue;
            }
            add_file(&mut zip, &name, &path, options);
        }
        zip.finish().unwrap();
    }
}
