use super::{config_profile::public_endpoint, TestEnvError};
use crate::cmd_module::parse_sln_module::find_project_paths;
use encoding_rs::{GBK, UTF_16BE, UTF_16LE};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File, Metadata};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use walkdir::WalkDir;

const IGNORED_DIRECTORIES: [&str; 5] = [".git", ".vs", "bin", "obj", "node_modules"];
const MAX_SCAN_FILE: u64 = 16 * 1024 * 1024;
static PROJECT_GUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^\s*Project\("[^"\r\n]+"\)\s*=\s*"[^"\r\n]*"\s*,\s*"([^"\r\n]+)"\s*,\s*"(\{[a-fA-F0-9-]{36}\})""#)
        .expect("valid solution project pattern")
});

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScanRequest {
    pub(super) csharp_root: Option<String>,
    #[serde(default, rename = "probePowerShell")]
    pub(super) probe_powershell: bool,
    solution: Option<String>,
    pda_root: Option<String>,
    build_config: Option<String>,
    platform: Option<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    solutions: Vec<String>,
    hosts: Vec<ScannedHost>,
    scripts: Vec<String>,
    pub(super) diagnostics: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScannedHost {
    project_file: String,
    launch: Vec<LaunchCandidate>,
    platform_mappings: Vec<PlatformMapping>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LaunchCandidate {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    aspnetcore_environment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    application_url: Option<String>,
    source_directory: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    working_directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    program_base_directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_config: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_config: Option<String>,
    settings_file: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PlatformMapping {
    pub solution_config: String,
    pub solution_platform: String,
    #[serde(skip)]
    pub project_config: String,
    pub project_platform: String,
}

pub(super) fn selected_project(
    root: &Path,
    solution: &Path,
    project: &Path,
    config: &str,
    platform: Option<&str>,
) -> Result<(String, PlatformMapping), TestEnvError> {
    let invalid = || {
        TestEnvError::new(
            "ProjectSelectionUnverified",
            "无法确认所选解决方案、项目和平台的完整映射",
        )
    };
    let solution = normalized_relative(Path::new(""), solution).ok_or_else(invalid)?;
    let project = normalized_relative(Path::new(""), project).ok_or_else(invalid)?;
    if !has_extension(&solution, "sln")
        || !has_extension(&project, "csproj")
        || !local_metadata(root, &project, false).is_some_and(|m| m.is_file())
    {
        return Err(invalid());
    }
    let text = decode_sln(&read_under(root, &solution).ok_or_else(invalid)?);
    let solution_dir = solution.parent().ok_or_else(invalid)?;
    let mut candidates = PROJECT_GUID.captures_iter(&text).filter(|candidate| {
        normalized_relative(solution_dir, Path::new(&candidate[1]))
            .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(project.as_os_str()))
    });
    let candidate = candidates
        .next()
        .filter(|_| candidates.next().is_none())
        .ok_or_else(invalid)?;
    let mappings = parse_platform_mappings(&text)
        .remove(&candidate[2].to_ascii_uppercase())
        .ok_or_else(invalid)?;
    let platform = platform.filter(|p| !p.is_empty());
    let mut matches = mappings.into_iter().filter(|entry| {
        entry.solution_config.eq_ignore_ascii_case(config)
            && platform.is_none_or(|p| entry.solution_platform.eq_ignore_ascii_case(p))
    });
    let mapping = matches.next().ok_or_else(invalid)?;
    if matches.next().is_some() {
        return Err(invalid());
    }
    let build_key = format!(
        "{}.{}|{}.Build.0",
        &candidate[2], mapping.solution_config, mapping.solution_platform
    );
    if !text.lines().any(|line| {
        line.split_once('=')
            .is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case(&build_key))
    }) {
        return Err(invalid());
    }
    Ok((candidate[1].replace('/', "\\"), mapping))
}

pub(super) fn scan(request: ScanRequest) -> Result<ScanResult, TestEnvError> {
    let mut result = ScanResult::default();
    if let Some(root) = request
        .csharp_root
        .as_deref()
        .filter(|root| !root.is_empty())
    {
        let root = scan_root(root, "C#")?;
        scan_solutions(root, &request, &mut result);
    }
    if let Some(root) = request.pda_root.as_deref().filter(|root| !root.is_empty()) {
        let root = scan_root(root, "PDA")?;
        scan_pda(root, &mut result);
    }
    Ok(result)
}

fn scan_root<'a>(path: &'a str, kind: &str) -> Result<&'a Path, TestEnvError> {
    let path = Path::new(path);
    if path.is_absolute()
        && fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir() && !is_link(&metadata))
    {
        return Ok(path);
    }
    Err(TestEnvError::new(
        "InvalidScanPath",
        &format!("请选择可读取的 {kind} 根目录"),
    ))
}

fn scan_solutions(root: &Path, request: &ScanRequest, result: &mut ScanResult) {
    let mut skipped = false;
    for entry in WalkDir::new(root)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0
                || (!ignored(entry.path())
                    && entry.metadata().is_ok_and(|metadata| !is_link(&metadata)))
        })
    {
        let Ok(entry) = entry else {
            skipped = true;
            continue;
        };
        if entry.file_type().is_file() && has_extension(entry.path(), "sln") {
            if let Ok(relative) = entry.path().strip_prefix(root) {
                result.solutions.push(relative_label(relative));
            }
        }
    }
    if skipped {
        result.diagnostics.push("部分目录不可读取，已跳过。".into());
    }

    let solution = match request
        .solution
        .as_deref()
        .filter(|solution| !solution.is_empty())
    {
        Some(solution) => {
            let solution = normalized_relative(Path::new(""), Path::new(solution));
            let selected = solution.as_deref().map(relative_label);
            match selected {
                Some(selected) if result.solutions.contains(&selected) => selected,
                _ => {
                    result
                        .diagnostics
                        .push("所选解决方案不在本次扫描候选中，请重新选择。".into());
                    return;
                }
            }
        }
        None if result.solutions.len() == 1 => result.solutions[0].clone(),
        None => return,
    };

    let Some(data) = read_under(root, Path::new(&solution)) else {
        result.diagnostics.push("无法读取所选解决方案。".into());
        return;
    };
    let text = decode_sln(&data);
    let paths = tauri::async_runtime::block_on(find_project_paths(&text));
    let guids: BTreeMap<_, _> = PROJECT_GUID
        .captures_iter(&text)
        .map(|project| {
            (
                project[1].replace('\\', "/"),
                project[2].to_ascii_uppercase(),
            )
        })
        .collect();
    let mut platform_mappings = parse_platform_mappings(&text);
    let solution_dir = Path::new(&solution)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    for project in paths {
        let Some(relative) = normalized_relative(solution_dir, Path::new(&project)) else {
            continue;
        };
        if !has_extension(&relative, "csproj")
            || !local_metadata(root, &relative, false).is_some_and(|metadata| metadata.is_file())
        {
            continue;
        }
        let project_file = relative_label(&relative);
        if result
            .hosts
            .iter()
            .any(|host| host.project_file == project_file)
        {
            continue;
        }
        let source_dir = relative.parent().unwrap_or_else(|| Path::new(""));
        let launch_file = source_dir.join("Properties").join("launchSettings.json");
        if local_metadata(root, &launch_file, false).is_none() {
            let stem = relative
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !(stem.ends_with("webclient") || stem.ends_with("webapihost")) {
                continue;
            }
        }
        let mappings = guids
            .get(&project)
            .and_then(|guid| platform_mappings.remove(guid))
            .unwrap_or_default();
        let program_base = program_base(root, &relative, &mappings, request);
        if program_base.is_none() {
            result
                .diagnostics
                .push(format!("{project_file} 的所选配置映射或程序基目录未核实。"));
        }
        let launch = launch_candidates(
            root,
            source_dir,
            &launch_file,
            program_base.as_deref(),
            &project_file,
            &mut result.diagnostics,
        );
        result.hosts.push(ScannedHost {
            project_file,
            launch,
            platform_mappings: mappings,
        });
    }
    result
        .hosts
        .sort_by(|left, right| left.project_file.cmp(&right.project_file));
}

fn scan_pda(root: &Path, result: &mut ScanResult) {
    let scripts = read_under(root, Path::new("package.json"))
        .and_then(|data| serde_json::from_slice::<Value>(without_utf8_bom(&data)).ok())
        .and_then(|mut package| {
            package
                .get_mut("scripts")
                .and_then(Value::as_object_mut)
                .map(std::mem::take)
        });
    if let Some(scripts) = scripts {
        result.scripts = scripts
            .into_iter()
            .filter_map(|(name, command)| command.is_string().then_some(name))
            .collect();
        result.scripts.sort();
    } else {
        result
            .diagnostics
            .push("无法读取 PDA 的 package.json scripts。".into());
    }
}

fn parse_platform_mappings(text: &str) -> BTreeMap<String, Vec<PlatformMapping>> {
    let mut result: BTreeMap<String, Vec<PlatformMapping>> = BTreeMap::new();
    let section = text
        .lines()
        .skip_while(|line| {
            !line
                .trim_start()
                .starts_with("GlobalSection(ProjectConfigurationPlatforms)")
        })
        .skip(1)
        .take_while(|line| line.trim() != "EndGlobalSection");
    for line in section {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let Some(active) = key.trim().strip_suffix(".ActiveCfg") else {
            continue;
        };
        let Some((guid, solution)) = active.split_once("}.") else {
            continue;
        };
        let Some((solution_config, solution_platform)) = solution.split_once('|') else {
            continue;
        };
        let Some((project_config, project_platform)) = value.trim().split_once('|') else {
            continue;
        };
        result
            .entry(format!("{guid}}}").to_ascii_uppercase())
            .or_default()
            .push(PlatformMapping {
                solution_config: solution_config.trim().into(),
                solution_platform: solution_platform.trim().into(),
                project_config: project_config.trim().into(),
                project_platform: project_platform.trim().into(),
            });
    }
    result
}

fn program_base(
    root: &Path,
    project: &Path,
    mappings: &[PlatformMapping],
    request: &ScanRequest,
) -> Option<PathBuf> {
    let build = request
        .build_config
        .as_deref()
        .filter(|value| !value.is_empty())
        .unwrap_or("Debug");
    let platform = request
        .platform
        .as_deref()
        .filter(|value| !value.is_empty());
    let mut selected = mappings.iter().filter(|entry| {
        entry.solution_config.eq_ignore_ascii_case(build)
            && platform
                .is_none_or(|platform| entry.solution_platform.eq_ignore_ascii_case(platform))
    });
    let mapping = selected.next()?;
    if selected.any(|entry| {
        entry.project_config != mapping.project_config
            || entry.project_platform != mapping.project_platform
    }) {
        return None;
    }
    let project_source = String::from_utf8(read_under(root, project)?).ok()?;
    // Prefer an existing conventional output candidate over guessing where custom MSBuild rules wrote files.
    if [
        "<OutputPath",
        "<BaseOutputPath",
        "<OutDir",
        "<AppendTargetFrameworkToOutputPath",
        "<AppendRuntimeIdentifierToOutputPath",
    ]
    .iter()
    .any(|element| project_source.contains(element))
    {
        return None;
    }
    let configuration = single_path_segment(&mapping.project_config)?;
    let framework = project_source
        .split_once("<TargetFramework>")?
        .1
        .split_once("</TargetFramework>")?
        .0
        .trim();
    let framework = single_path_segment(framework)?;
    let conventional_dir = project.parent()?.join("bin");
    let platform_output = single_path_segment(&mapping.project_platform).map(|platform| {
        conventional_dir
            .join(platform)
            .join(configuration)
            .join(framework)
    });
    platform_output
        .into_iter()
        .chain([conventional_dir.join(configuration).join(framework)])
        .find(|path| local_metadata(root, path, true).is_some_and(|metadata| metadata.is_dir()))
}

fn launch_candidates(
    root: &Path,
    source_dir: &Path,
    launch_file: &Path,
    program_base: Option<&Path>,
    project_file: &str,
    diagnostics: &mut Vec<String>,
) -> Vec<LaunchCandidate> {
    let Some(settings) = read_under(root, launch_file)
        .and_then(|data| serde_json::from_slice::<Value>(without_utf8_bom(&data)).ok())
    else {
        diagnostics.push(format!(
            "{project_file} 缺少可读取的 Properties/launchSettings.json。"
        ));
        return Vec::new();
    };
    let Some(profiles) = settings.get("profiles").and_then(Value::as_object) else {
        diagnostics.push(format!(
            "{project_file} 的 launchSettings.json 未定义启动项。"
        ));
        return Vec::new();
    };
    diagnostics.push(format!(
        "{project_file} 的配置路径按启动项环境和常见文件名推导，实际加载规则未核实。"
    ));
    profiles
        .iter()
        .filter_map(|(name, profile)| {
            let profile = profile.as_object()?;
            let aspnetcore_environment = profile
                .get("environmentVariables")
                .and_then(|vars| vars.get("ASPNETCORE_ENVIRONMENT"))
                .and_then(Value::as_str)
                .and_then(single_path_segment)
                .map(str::to_owned);
            let application_url = profile
                .get("applicationUrl")
                .and_then(Value::as_str)
                .and_then(|addresses| {
                    let urls: Option<Vec<_>> = addresses
                        .split(';')
                        .map(|address| public_endpoint(address.trim()).ok())
                        .collect();
                    if urls.is_none() {
                        diagnostics.push(format!(
                            "{project_file} 的启动项包含无法公开展示的监听地址。"
                        ));
                    }
                    urls.map(|urls| urls.join(";"))
                });
            let working_directory = if let Some(directory) =
                profile.get("workingDirectory").and_then(Value::as_str)
            {
                let supplied = Path::new(directory);
                let relative = if supplied.is_absolute() {
                    supplied
                        .strip_prefix(root)
                        .ok()
                        .and_then(|path| normalized_relative(Path::new(""), path))
                } else {
                    normalized_relative(source_dir, supplied)
                };
                relative
                    .filter(|path| {
                        local_metadata(root, path, true).is_some_and(|metadata| metadata.is_dir())
                    })
                    .map(|path| display_path(root, &path))
            } else {
                (profile.get("commandName").and_then(Value::as_str) == Some("Project"))
                    .then(|| display_path(root, source_dir))
            };
            let environment = aspnetcore_environment.as_deref();
            Some(LaunchCandidate {
                name: name.clone(),
                source_directory: display_path(root, source_dir),
                working_directory,
                program_base_directory: program_base.map(|path| display_path(root, path)),
                source_config: config_candidate(root, source_dir, environment),
                output_config: program_base
                    .and_then(|dir| config_candidate(root, dir, environment)),
                settings_file: display_path(root, launch_file),
                aspnetcore_environment,
                application_url,
            })
        })
        .collect()
}

fn config_candidate(root: &Path, dir: &Path, environment: Option<&str>) -> Option<String> {
    let specific = environment.map(|value| dir.join(format!("appsettings.{value}.json")));
    specific
        .into_iter()
        .chain([dir.join("appsettings.json")])
        .find(|path| local_metadata(root, path, true).is_some_and(|metadata| metadata.is_file()))
        .map(|path| display_path(root, &path))
}

pub(super) fn normalized_relative(base: &Path, addition: &Path) -> Option<PathBuf> {
    let mut output = base.to_path_buf();
    for component in addition.components() {
        match component {
            Component::Normal(segment) => output.push(segment),
            Component::CurDir => {}
            Component::ParentDir if output.pop() => {}
            _ => return None,
        }
    }
    Some(output)
}

pub(super) fn local_metadata(root: &Path, path: &Path, allow_bin: bool) -> Option<Metadata> {
    let mut current = root.to_path_buf();
    let mut metadata = fs::symlink_metadata(root).ok()?;
    for component in path.components() {
        let Component::Normal(segment) = component else {
            return None;
        };
        if ignored(Path::new(segment)) && !(allow_bin && segment.eq_ignore_ascii_case("bin")) {
            return None;
        }
        current.push(segment);
        metadata = fs::symlink_metadata(&current).ok()?;
        if is_link(&metadata) {
            return None;
        }
    }
    Some(metadata)
}

pub(super) fn read_under(root: &Path, path: &Path) -> Option<Vec<u8>> {
    let metadata = local_metadata(root, path, false)?;
    if !metadata.is_file() || metadata.len() > MAX_SCAN_FILE {
        return None;
    }
    let mut data = Vec::new();
    File::open(root.join(path))
        .ok()?
        .take(MAX_SCAN_FILE + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() as u64 <= MAX_SCAN_FILE).then_some(data)
}

fn ignored(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        IGNORED_DIRECTORIES
            .iter()
            .any(|directory| name.eq_ignore_ascii_case(directory))
    })
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
}

pub(super) fn single_path_segment(value: &str) -> Option<&str> {
    (!value.is_empty()
        && !value.ends_with(['.', ' '])
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | ' ')))
    .then_some(value)
}

fn relative_label(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn display_path(root: &Path, path: &Path) -> String {
    root.join(path).to_string_lossy().into_owned()
}

fn without_utf8_bom(data: &[u8]) -> &[u8] {
    data.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(data)
}

fn decode_sln(data: &[u8]) -> String {
    if let Some(bytes) = data.strip_prefix(&[0xff, 0xfe]) {
        return UTF_16LE.decode(bytes).0.into_owned();
    }
    if let Some(bytes) = data.strip_prefix(&[0xfe, 0xff]) {
        return UTF_16BE.decode(bytes).0.into_owned();
    }
    let data = without_utf8_bom(data);
    std::str::from_utf8(data)
        .map(str::to_owned)
        .unwrap_or_else(|_| GBK.decode(data).0.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ScanFixture(PathBuf);

    impl ScanFixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("smom-scan-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn write(&self, path: &str, content: &str) {
            let file = self.0.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
    }

    impl Drop for ScanFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn phase1_scan_distinguishes_hosts_and_reports_selected_platform() {
        let fixture = ScanFixture::new();
        fixture.write(
            "nested/test.sln",
            r#"Microsoft Visual Studio Solution File, Format Version 12.00
Project("{11111111-0000-0000-0000-000000000000}") = "WebClient", "..\A\WebClient.csproj", "{AAAAAAAA-0000-0000-0000-000000000000}"
EndProject
Project("{11111111-0000-0000-0000-000000000000}") = "WebClient", "..\B\WebClient.csproj", "{BBBBBBBB-0000-0000-0000-000000000000}"
EndProject
Global
 GlobalSection(ProjectConfigurationPlatforms) = postSolution
  {AAAAAAAA-0000-0000-0000-000000000000}.Debug|x64.ActiveCfg = DevBuild|x64
  {AAAAAAAA-0000-0000-0000-000000000000}.Debug|x64.Build.0 = DevBuild|x64
  {BBBBBBBB-0000-0000-0000-000000000000}.Debug|x64.ActiveCfg = Debug|AnyCPU
 EndGlobalSection
EndGlobal"#,
        );
        let project = "<Project><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup></Project>";
        fixture.write("A/WebClient.csproj", project);
        fixture.write("B/WebClient.csproj", project);
        fixture.write("A/appsettings.Development.json", "{}");
        fixture.write(
            "A/bin/x64/DevBuild/net8.0/appsettings.Development.json",
            "{}",
        );
        fixture.write("obj/ignored.sln", "");
        fixture.write(".VS/ignored.sln", "");
        fixture.write(
            "PDA/package.json",
            r#"{"scripts":{"dev":"do not expose executable text","check":"test"}}"#,
        );
        let launch = r#"{
          "profiles": {
            "Local": {
              "commandName": "Project",
              "applicationUrl": "http://localhost:5000;https://localhost:5001",
              "environmentVariables": {"ASPNETCORE_ENVIRONMENT": "Development", "PASSWORD": "HIDDEN"}
            },
            "Remote": {
              "commandName": "Executable",
              "applicationUrl": "http://name:HIDDEN@localhost:5002"
            }
          }
        }"#;
        fixture.write("A/Properties/launchSettings.json", launch);
        fixture.write("B/Properties/launchSettings.json", launch);
        let result = scan(ScanRequest {
            probe_powershell: false,
            csharp_root: Some(fixture.0.display().to_string()),
            solution: None,
            pda_root: Some(fixture.0.join("PDA").display().to_string()),
            build_config: Some("Debug".into()),
            platform: Some("x64".into()),
        })
        .unwrap();
        assert_eq!(result.solutions, ["nested/test.sln"]);
        assert_eq!(result.scripts, ["check", "dev"]);
        assert_eq!(
            result
                .hosts
                .iter()
                .map(|host| host.project_file.as_str())
                .collect::<Vec<_>>(),
            ["A/WebClient.csproj", "B/WebClient.csproj"]
        );
        assert_eq!(result.hosts[0].platform_mappings.len(), 1);
        assert_eq!(result.hosts[0].platform_mappings[0].project_platform, "x64");
        let local = result.hosts[0]
            .launch
            .iter()
            .find(|launch| launch.name == "Local")
            .unwrap();
        assert_eq!(local.aspnetcore_environment.as_deref(), Some("Development"));
        assert!(local
            .application_url
            .as_ref()
            .unwrap()
            .contains("https://localhost:5001"));
        let output_file = Path::new("A")
            .join("bin")
            .join("x64")
            .join("DevBuild")
            .join("net8.0")
            .join("appsettings.Development.json");
        assert_eq!(
            local.output_config,
            Some(display_path(&fixture.0, &output_file))
        );
        assert_eq!(
            local.working_directory,
            Some(display_path(&fixture.0, Path::new("A")))
        );
        assert!(result.hosts[1]
            .launch
            .iter()
            .all(|launch| launch.program_base_directory.is_none()));
        let public = serde_json::to_string(&result).unwrap();
        assert!(!public.contains("HIDDEN"));
        assert!(!public.contains("do not expose executable text"));
    }

    #[test]
    fn phase1_scan_rejects_paths_escaping_root() {
        assert!(normalized_relative(Path::new("nested"), Path::new("../../outside.sln")).is_none());
        assert_eq!(
            normalized_relative(Path::new("nested"), Path::new("../project.sln")),
            Some(PathBuf::from("project.sln"))
        );
        assert!(scan_root("relative", "C#").is_err());
    }
}
