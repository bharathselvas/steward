use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DesktopEntry {
    pub desktop_id: String,
    pub name: String,
    pub exec: String,
    pub icon: Option<String>,
    pub appimage_version: Option<String>,
}

pub(crate) fn parse(path: &Path, contents: &str, locale: Option<&str>) -> Option<DesktopEntry> {
    let mut in_main_section = false;
    let mut entry_type = None;
    let mut name = None;
    let mut localized_name = None;
    let mut exec = None;
    let mut icon = None;
    let mut appimage_version = None;
    let mut hidden = false;
    let mut no_display = false;

    for line in contents.lines().map(|line| line.trim_end_matches('\r')) {
        if line.starts_with('[') && line.ends_with(']') {
            in_main_section = line == "[Desktop Entry]";
            continue;
        }
        if !in_main_section || line.is_empty() || line.starts_with('#') {
            continue;
        }

        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key {
            "Type" => entry_type = Some(value),
            "Name" => name = Some(value),
            "Exec" => exec = Some(value),
            "Icon" => icon = Some(value),
            "X-AppImage-Version" => appimage_version = Some(value),
            "Hidden" => hidden = value.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = value.eq_ignore_ascii_case("true"),
            _ if locale.is_some_and(|locale| {
                key.strip_prefix("Name[")
                    .and_then(|value| value.strip_suffix(']'))
                    == Some(locale)
            }) =>
            {
                localized_name = Some(value);
            }
            _ => {}
        }
    }

    if entry_type != Some("Application") || hidden || no_display {
        return None;
    }

    let name = localized_name.or(name)?;
    let name = unescape(name);
    if name.trim().is_empty() {
        return None;
    }
    let exec = exec?.trim();
    if exec.is_empty() {
        return None;
    }

    let desktop_id = path.file_name()?.to_str()?.strip_suffix(".desktop")?;
    Some(DesktopEntry {
        desktop_id: desktop_id.to_owned(),
        name,
        exec: exec.to_owned(),
        icon: icon
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        appimage_version: appimage_version
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
    })
}

pub(crate) fn first_exec_argument(exec: &str) -> Option<String> {
    let mut result = String::new();
    let mut quoted = false;
    let mut escaped = false;
    let mut started = false;

    for character in exec.chars() {
        if escaped {
            result.push(character);
            escaped = false;
            started = true;
            continue;
        }
        match character {
            '\\' => escaped = true,
            '"' => {
                quoted = !quoted;
                started = true;
            }
            character if character.is_whitespace() && !quoted => {
                if started {
                    break;
                }
            }
            character => {
                result.push(character);
                started = true;
            }
        }
    }

    if escaped || quoted || !started {
        None
    } else {
        Some(result)
    }
}

fn unescape(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut characters = value.chars();

    while let Some(character) = characters.next() {
        if character == '\\' {
            match characters.next() {
                Some('s') => result.push(' '),
                Some('n') => result.push('\n'),
                Some('t') => result.push('\t'),
                Some('r') => result.push('\r'),
                Some('\\') => result.push('\\'),
                Some(other) => {
                    result.push('\\');
                    result.push(other);
                }
                None => result.push('\\'),
            }
        } else {
            result.push(character);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_visible_application_and_uses_matching_locale_name() {
        let entry = parse(
            Path::new("example.desktop"),
            "[Desktop Entry]\nType=Application\nName=Example\nName[en_GB]=Example UK\nExec=\"/home/user/My App.AppImage\" %U\n",
            Some("en_GB"),
        )
        .expect("visible application should parse");

        assert_eq!(entry.name, "Example UK");
        assert_eq!(entry.appimage_version.as_deref(), None);
        assert_eq!(
            first_exec_argument(&entry.exec).as_deref(),
            Some("/home/user/My App.AppImage")
        );
    }

    #[test]
    fn rejects_hidden_non_application_and_malformed_exec_entries() {
        assert!(parse(
            Path::new("hidden.desktop"),
            "[Desktop Entry]\nType=Application\nName=Hidden\nExec=/tmp/app.AppImage\nNoDisplay=true\n",
            None
        )
        .is_none());
        assert!(parse(
            Path::new("folder.desktop"),
            "[Desktop Entry]\nType=Link\nName=Folder\nExec=/tmp/app.AppImage\n",
            None
        )
        .is_none());
        assert_eq!(first_exec_argument("\"/tmp/broken"), None);
    }
}
