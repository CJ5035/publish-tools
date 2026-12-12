use super::workspace_commands::write;
use crate::workspace::Scope;
use quick_xml::{events::Event, Reader};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeRequest {
    project_paths: Vec<String>,
}

#[tauri::command]
pub fn workspace_build_scopes(request: ScopeRequest) -> Vec<Scope> {
    scopes(&request.project_paths)
}

pub(crate) fn scopes(projects: &[String]) -> Vec<Scope> {
    let mut seen = BTreeSet::new();
    let mut paths = BTreeSet::new();
    for project in projects {
        if inspect(Path::new(project), &mut seen, &mut paths).is_none() {
            return vec![write("*")];
        }
    }
    paths.iter().map(|path| write(path)).collect()
}

fn literal_path(parent: &Path, value: &str) -> Option<PathBuf> {
    let value = value.trim();
    if value.is_empty() || value.contains(['$', '@', '%', '*', '?', ';', '\0']) {
        return None;
    }
    let joined = std::path::absolute(parent.join(value)).ok()?;
    let mut resolved = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::ParentDir => {
                if !resolved.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            _ => resolved.push(component.as_os_str()),
        }
    }
    Some(resolved)
}

fn inspect(path: &Path, seen: &mut BTreeSet<PathBuf>, paths: &mut BTreeSet<String>) -> Option<()> {
    let project = fs::canonicalize(path).ok()?;
    if !project
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|value| {
            value.eq_ignore_ascii_case("csproj") || value.eq_ignore_ascii_case("proj")
        })
    {
        return None;
    }
    if !seen.insert(project.clone()) {
        return Some(());
    }
    if seen.len() > 256 || fs::metadata(&project).ok()?.len() > 1024 * 1024 {
        return None;
    }
    let parent = project.parent()?;
    paths.insert(parent.to_str()?.to_owned());
    let source = fs::read_to_string(&project).ok()?;
    let mut reader = Reader::from_str(&source);
    reader.trim_text(true);
    let mut buffer = Vec::new();
    let mut stack: Vec<Vec<u8>> = Vec::new();
    let mut references = Vec::new();
    let mut found_root = false;
    loop {
        match reader.read_event(&mut buffer).ok()? {
            event @ (Event::Start(_) | Event::Empty(_)) => {
                let (element, empty) = match event {
                    Event::Start(element) => (element, false),
                    Event::Empty(element) => (element, true),
                    _ => unreachable!(),
                };
                let name = element.local_name();
                if stack.is_empty() {
                    if found_root || name != b"Project" {
                        return None;
                    }
                    found_root = true;
                }
                // Only these native MSBuild elements have effects confined to literal paths.
                // SDKs, imports, arbitrary tasks and expression-based paths require the global lease.
                if !matches!(
                    name,
                    b"Project"
                        | b"PropertyGroup"
                        | b"ItemGroup"
                        | b"Target"
                        | b"Message"
                        | b"ProjectReference"
                        | b"OutputPath"
                        | b"BaseOutputPath"
                        | b"OutDir"
                        | b"IntermediateOutputPath"
                        | b"BaseIntermediateOutputPath"
                        | b"Compile"
                        | b"None"
                        | b"Content"
                        | b"MakeDir"
                        | b"WriteLinesToFile"
                ) {
                    return None;
                }
                for attribute in element.attributes() {
                    let attribute = attribute.ok()?;
                    let value = attribute.unescape_and_decode_value(&reader).ok()?;
                    match (name, attribute.key) {
                        (b"Project", b"xmlns" | b"DefaultTargets" | b"ToolsVersion")
                        | (
                            b"Target",
                            b"Name" | b"DependsOnTargets" | b"BeforeTargets" | b"AfterTargets",
                        )
                        | (b"Message", b"Text" | b"Importance")
                        | (
                            b"WriteLinesToFile",
                            b"Lines" | b"Overwrite" | b"WriteOnlyWhenDifferent" | b"Encoding",
                        ) => {}
                        (b"ProjectReference", b"Include") => {
                            references.push(literal_path(parent, &value)?)
                        }
                        (b"Compile" | b"None" | b"Content", b"Include")
                        | (b"MakeDir", b"Directories")
                        | (b"WriteLinesToFile", b"File") => {
                            paths.insert(literal_path(parent, &value)?.to_str()?.to_owned());
                        }
                        _ => return None,
                    }
                }
                if !empty {
                    stack.push(name.to_vec());
                }
            }
            Event::End(_) => {
                stack.pop()?;
            }
            Event::Text(value) => {
                let value = value.unescape_and_decode(&reader).ok()?;
                if matches!(
                    stack.last().map(Vec::as_slice),
                    Some(
                        b"OutputPath"
                            | b"BaseOutputPath"
                            | b"OutDir"
                            | b"IntermediateOutputPath"
                            | b"BaseIntermediateOutputPath"
                    )
                ) {
                    paths.insert(literal_path(parent, &value)?.to_str()?.to_owned());
                } else if !value.trim().is_empty() {
                    return None;
                }
            }
            Event::Decl(_) | Event::Comment(_) => {}
            Event::Eof => break,
            _ => return None,
        }
        buffer.clear();
    }
    if !found_root || !stack.is_empty() {
        return None;
    }
    for reference in references {
        inspect(&reference, seen, paths)?;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase2_lease_build_includes_referenced_roots_and_redirected_outputs() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let project = root.join("A").join("A.csproj");
        fs::create_dir_all(project.parent().unwrap()).unwrap();
        fs::create_dir(root.join("B")).unwrap();
        fs::write(&project, r#"<Project><ItemGroup><ProjectReference Include="..\B\B.csproj" /></ItemGroup><PropertyGroup><OutDir>..\out</OutDir></PropertyGroup><Target Name="Build"><Message Text="ok"/></Target></Project>"#).unwrap();
        fs::write(
            root.join("B/B.csproj"),
            r#"<Project><Target Name="Build"/></Project>"#,
        )
        .unwrap();
        let project = project.to_string_lossy().into_owned();
        let scopes_found = scopes(std::slice::from_ref(&project));
        assert_eq!(scopes_found.len(), 3);
        assert!(scopes_found.iter().any(|scope| scope.path.ends_with("out")));
        fs::write(
            root.join("B/B.csproj"),
            r#"<Project Sdk="Microsoft.NET.Sdk" />"#,
        )
        .unwrap();
        assert_eq!(scopes(&[project])[0].path, "*");
        fs::remove_dir_all(root).unwrap();
    }
}
