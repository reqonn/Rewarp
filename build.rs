//! Gives every Windows binary its icon, application manifest and version info.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const COPYRIGHT: &str = "Copyright 2026 reqonn and contributors. GPL-3.0-only";
const COMMENTS: &str = "Open-source game clipper (GPL-3.0)";

/// Each binary with the description Windows shows for it.
const BINARIES: [(&str, &str); 2] = [("rewarp", "Rewarp"), ("rewarp-recorder", "Rewarp Recorder")];

const DEFAULT_PROGRAM_FILES: &str = r"C:\Program Files (x86)";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let project = env_path("CARGO_MANIFEST_DIR");
    let out = env_path("OUT_DIR");

    // Ask about the target, not the machine running this script: only Windows
    // programs can carry these resources.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // Resources are cosmetic for a developer build, so a machine without
        // the Windows SDK gets a warning instead of a broken build.
        if let Err(reason) = add_resources(&project, &out) {
            if env::var("PROFILE").as_deref() == Ok("release") {
                panic!("Release binaries require an icon, manifest and version info: {reason}");
            }
            println!("cargo:warning=Building without icon, manifest and version info: {reason}");
        }
    }
}

/// Reads a path variable that Cargo always sets for build scripts.
fn env_path(name: &str) -> PathBuf {
    env::var_os(name)
        .unwrap_or_else(|| panic!("Cargo did not set {name}"))
        .into()
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// Compiles one resource file per binary and links each into its own binary.
fn add_resources(project: &Path, out: &Path) -> Result<(), String> {
    let icon = project.join("assets").join("icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let compiler = find_resource_compiler().ok_or("rc.exe from the Windows SDK was not found")?;
    let version = four_part_version(&env::var("CARGO_PKG_VERSION").unwrap_or_default());

    let manifest = out.join("app.manifest");
    write(&manifest, manifest_xml(&version).as_bytes())?;

    let mut compiled = Vec::new();
    for (binary, description) in BINARIES {
        let script = out.join(format!("{binary}.rc"));
        let text = resource_script(binary, description, &version, &icon, &manifest);
        write(&script, text.as_bytes())?;
        compiled.push((binary, compile(&compiler, &script)?));
    }

    // Link only after everything compiled, so a failure leaves all binaries
    // without resources rather than a confusing mix.
    for (binary, resource) in compiled {
        println!("cargo:rustc-link-arg-bin={binary}={}", resource.display());
    }
    Ok(())
}

/// Finds rc.exe in the newest installed Windows SDK that has one.
fn find_resource_compiler() -> Option<PathBuf> {
    // The environment knows about Windows installed on another drive. The usual
    // place is a fallback for shells that drop this oddly named variable.
    let from_environment = env::var_os("ProgramFiles(x86)").map(PathBuf::from);
    from_environment
        .into_iter()
        .chain([PathBuf::from(DEFAULT_PROGRAM_FILES)])
        .find_map(|root| newest_compiler_in(&root.join(r"Windows Kits\10\bin")))
}

fn newest_compiler_in(bin: &Path) -> Option<PathBuf> {
    fs::read_dir(bin)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let version = parse_version(entry.file_name().to_str()?)?;
            let compiler = entry.path().join("x64").join("rc.exe");
            compiler.is_file().then_some((version, compiler))
        })
        .max()
        .map(|(_, compiler)| compiler)
}

/// Splits a version into numbers, because as text "9" would beat "10".
/// Folders that are not versions, such as `x64`, give `None`.
fn parse_version(name: &str) -> Option<Vec<u32>> {
    name.split('.').map(|part| part.parse().ok()).collect()
}

/// Windows versions have four numbers and Cargo's have three. Suffixes such as
/// `-beta.1` are dropped because Windows only takes numbers.
fn four_part_version(cargo_version: &str) -> String {
    let numbers = cargo_version.split(['-', '+']).next().unwrap_or_default();
    format!("{numbers}.0")
}

fn manifest_xml(version: &str) -> String {
    // dpiAware is for Windows versions that do not know dpiAwareness.
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="reqonn.Rewarp" version="{version}"/>
  <description>Rewarp</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#
    )
}

/// Writes the resource script for one binary.
fn resource_script(
    binary: &str,
    description: &str,
    version: &str,
    icon: &Path,
    manifest: &Path,
) -> String {
    let icon_line = format!("1 ICON {}\n", quoted(icon));
    let manifest_path = quoted(manifest);
    let version_info = version_info(binary, description, version);
    // Resource type 24 is a manifest, and id 1 is the one Windows reads when it
    // starts a program.
    format!("{icon_line}1 24 {manifest_path}\n{version_info}")
}

/// Quotes a path for a resource script, where a backslash starts an escape.
fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.display().to_string().replace('\\', "\\\\"))
}

fn version_info(binary: &str, description: &str, version: &str) -> String {
    let numbers = version.replace('.', ",");
    let values: String = [
        ("CompanyName", "reqonn"),
        ("ProductName", "Rewarp"),
        ("FileDescription", description),
        ("FileVersion", version),
        ("ProductVersion", version),
        ("InternalName", binary),
        ("OriginalFilename", &format!("{binary}.exe")),
        ("LegalCopyright", COPYRIGHT),
        ("Comments", COMMENTS),
    ]
    .iter()
    .map(|(name, value)| format!("      VALUE \"{name}\", \"{value}\"\n"))
    .collect();

    // Plain numbers instead of the SDK's names, so no header has to be found:
    // FILEOS 0x40004 is 32/64-bit Windows and FILETYPE 1 is an application.
    // The language (0x0409, US English) and code page (1200, Unicode) appear
    // twice and must match, or Windows finds no text.
    format!(
        r#"1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
{values}    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#
    )
}

/// Runs rc.exe and returns the path of the compiled resource.
fn compile(compiler: &Path, script: &Path) -> Result<PathBuf, String> {
    let resource = script.with_extension("res");
    let output = Command::new(compiler)
        // The script is UTF-8, which matters when a folder name has accents.
        .args(["/nologo", "/c65001", "/fo"])
        .arg(&resource)
        .arg(script)
        .output()
        .map_err(|error| format!("cannot run {}: {error}", compiler.display()))?;
    if output.status.success() {
        return Ok(resource);
    }
    // rc.exe reports on several lines, but a Cargo warning is a single one.
    let messages =
        String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    let messages = messages.split_whitespace().collect::<Vec<_>>().join(" ");
    Err(format!("rc.exe failed: {messages}"))
}
