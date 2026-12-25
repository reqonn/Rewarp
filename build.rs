//! Prepares the files the installer embeds and gives every Windows binary its
//! icon, application manifest and version info.

use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

const COPYRIGHT: &str = "Copyright 2026 reqonn and contributors. Parts by BioBuch. GPL-3.0-only";
const COMMENTS: &str = "Open-source game clipper (GPL-3.0)";

/// The programs the installer carries inside itself.
const EMBEDDED_PROGRAMS: [&str; 2] = ["rewarp.exe", "rewarp-recorder.exe"];

/// Each binary with the description Windows shows for it.
const BINARIES: [(&str, &str); 3] = [
    ("rewarp", "Rewarp"),
    ("rewarp-recorder", "Rewarp Recorder"),
    ("Rewarp-Setup", "Rewarp Setup"),
];

const DEFAULT_PROGRAM_FILES: &str = r"C:\Program Files (x86)";
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let project = env_path("CARGO_MANIFEST_DIR");
    let out = env_path("OUT_DIR");

    for name in EMBEDDED_PROGRAMS {
        stage_program(&project.join("dist").join(name), &out.join(name));
    }

    // Ask about the target, not the machine running this script: only Windows
    // programs can carry these resources.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // Resources are cosmetic for a developer build, so a machine without
        // the Windows SDK gets a warning instead of a broken build.
        if let Err(reason) = add_resources(&project, &out) {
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

fn watch(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
}

/// Puts a program where the installer's `include_bytes!` looks for it.
fn stage_program(source: &Path, target: &Path) {
    watch(source);
    let bytes = match fs::read(source) {
        Ok(bytes) => bytes,
        // The programs come from this same package, so on a first build they do
        // not exist yet. An empty stand-in lets the installer compile anyway.
        Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
        // Any other error must stop the build, or a locked file would quietly
        // produce an installer with nothing in it.
        Err(error) => panic!("cannot read {}: {error}", source.display()),
    };
    write(target, &bytes).unwrap_or_else(|error| panic!("{error}"));
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// Compiles one resource file per binary and links each into its own binary.
fn add_resources(project: &Path, out: &Path) -> Result<(), String> {
    let icon = prepare_icon(&project.join("assets").join("icon.png"), out)?;
    let compiler = find_resource_compiler().ok_or("rc.exe from the Windows SDK was not found")?;
    let version = four_part_version(&env::var("CARGO_PKG_VERSION").unwrap_or_default());

    let manifest = out.join("app.manifest");
    write(&manifest, manifest_xml(&version).as_bytes())?;

    let mut compiled = Vec::new();
    for (binary, description) in BINARIES {
        let script = out.join(format!("{binary}.rc"));
        let text = resource_script(binary, description, &version, icon.as_deref(), &manifest);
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

/// Turns the PNG into an .ico, or returns `None` when there is no usable PNG.
fn prepare_icon(png_path: &Path, out: &Path) -> Result<Option<PathBuf>, String> {
    watch(png_path);
    let Ok(png) = fs::read(png_path) else {
        return Ok(None);
    };
    if !png.starts_with(PNG_SIGNATURE) {
        return Ok(None);
    }
    let ico_path = out.join("icon.ico");
    write(&ico_path, &wrap_png_as_ico(&png)?)?;
    Ok(Some(ico_path))
}

/// Windows accepts a PNG as is inside an .ico, so only a header is needed.
fn wrap_png_as_ico(png: &[u8]) -> Result<Vec<u8>, String> {
    const HEADER_SIZE: u32 = 6 + 16;
    let png_size = u32::try_from(png.len()).map_err(|_| "the icon is too large")?;

    let mut ico = Vec::new();
    // File header: reserved, type 1 (icon), one image.
    for field in [0u16, 1, 1] {
        ico.extend(field.to_le_bytes());
    }
    // Width and height are single bytes, so 0 stands for 256. After them come
    // the palette size (none) and a reserved byte.
    ico.extend([0u8; 4]);
    // One colour plane, 32 bits per pixel.
    for field in [1u16, 32] {
        ico.extend(field.to_le_bytes());
    }
    // How long the image is and where it starts.
    for field in [png_size, HEADER_SIZE] {
        ico.extend(field.to_le_bytes());
    }
    ico.extend(png);
    Ok(ico)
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
    // Without asInvoker, Windows guesses from the word "Setup" in the file name
    // that the installer needs administrator rights and prompts for them.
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
    icon: Option<&Path>,
    manifest: &Path,
) -> String {
    let icon_line = icon.map_or(String::new(), |path| format!("1 ICON {}\n", quoted(path)));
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
