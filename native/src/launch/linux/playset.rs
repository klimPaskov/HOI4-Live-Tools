//! Prepare the selected launcher descriptors before creating the run. Only the
//! content path changes. The game reads the original mod content in place.
use super::{json_new, uid, write_new, Error, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Load {
    #[serde(default)]
    disabled_dlcs: Vec<String>,
    enabled_mods: Vec<String>,
}

#[derive(Default)]
pub(super) struct Playset {
    load: Load,
    descriptors: Vec<String>,
}

fn invalid(message: &str) -> Error {
    Error::new("invalid_playset", message)
}

fn safe_path(s: &str) -> bool {
    !s.contains(['"', '\\'])
        && !s.chars().any(char::is_control)
        && s.strip_prefix('/')
            .unwrap_or(s)
            .split('/')
            .all(|c| !matches!(c, "" | "." | ".."))
}

fn source(path: &Path) -> Result<String> {
    // Launcher inputs may be on a shared mount. Check ownership, a direct
    // regular file and stability while reading. The staged copies are private.
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() || path.canonicalize()? != path {
        return Err(invalid("Expected a direct path to a launcher file"));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    if !m.is_file() || (m.dev(), m.ino()) != (before.dev(), before.ino()) || m.uid() != uid() {
        return Err(invalid(
            "Expected a regular launcher file owned by the current user",
        ));
    }
    let mut text = String::new();
    file.take(65537).read_to_string(&mut text)?;
    let after = fs::symlink_metadata(path)?;
    if text.len() > 65536
        || m.len() != text.len() as u64
        || (m.dev(), m.ino(), m.ctime(), m.ctime_nsec())
            != (after.dev(), after.ino(), after.ctime(), after.ctime_nsec())
    {
        return Err(invalid("Launcher file changed or exceeds 64 KiB"));
    }
    Ok(text)
}

impl Playset {
    pub(super) fn read(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        if !path.is_absolute()
            || !path.ends_with("dlc_load.json")
            || !path.to_str().is_some_and(safe_path)
        {
            return Err(invalid("playset must be an absolute path to dlc_load.json"));
        }
        let user = path
            .parent()
            .ok_or_else(|| invalid("Missing playset folder"))?;
        let text =
            source(path).map_err(|e| invalid(&format!("Cannot read dlc_load.json ({e})")))?;
        let load: Load = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|_| invalid("Expected a launcher playset with an enabled_mods list"))?;
        if load
            .disabled_dlcs
            .iter()
            .any(|d| d.starts_with('/') || !safe_path(d))
        {
            return Err(invalid("Expected relative disabled DLC names"));
        }
        let mut descriptors = Vec::new();
        let mut names = HashSet::new();
        let mut targets = HashSet::new();
        let mut total = 0;
        for entry in &load.enabled_mods {
            if !safe_path(entry)
                || !entry
                    .strip_prefix("mod/")
                    .is_some_and(|s| !s.contains('/') && s.len() > 4 && s.ends_with(".mod"))
                || !names.insert(entry)
            {
                return Err(invalid("Expected unique mod/<name>.mod entries"));
            }
            let (descriptor, target) = source(&user.join(entry))
                .and_then(|s| rewrite(&s, user))
                .map_err(|e| invalid(&format!("Cannot load {entry} ({e})")))?;
            if !targets.insert(target) {
                return Err(invalid("Multiple enabled descriptors select the same mod"));
            }
            total += descriptor.len();
            if total > 16 << 20 {
                return Err(invalid("Combined mod descriptors exceed 16 MiB"));
            }
            descriptors.push(descriptor);
        }
        Ok(Self { load, descriptors })
    }

    pub(super) fn write(&self, user: &Path) -> Result<()> {
        if !self.descriptors.is_empty() {
            fs::DirBuilder::new().mode(0o700).create(user.join("mod"))?;
            for (name, text) in self.load.enabled_mods.iter().zip(&self.descriptors) {
                write_new(&user.join(name), text.as_bytes())?;
            }
        }
        json_new(&user.join("dlc_load.json"), &self.load)
    }
}

// Keep byte positions for a single substitution. Tolerant catalogue parsers
// intentionally accept malformed assignments, which could hide a second path.
fn token<'a>(input: &mut &'a str) -> Result<&'a str> {
    let mut s = input.trim_start();
    while s.starts_with('#') {
        s = s.split_once('\n').map_or("", |(_, tail)| tail.trim_start());
    }
    let n = match s.as_bytes().first() {
        None => 0,
        Some(b'=' | b'{' | b'}') => 1,
        Some(b'"') => {
            s[1..]
                .find('"')
                .ok_or_else(|| invalid("Unclosed descriptor string"))?
                + 2
        }
        _ => s
            .find(|c: char| c.is_whitespace() || "={}#\"".contains(c))
            .unwrap_or(s.len()),
    };
    *input = &s[n..];
    Ok(&s[..n])
}

fn rewrite(text: &str, user: &Path) -> Result<(String, PathBuf)> {
    if text.contains('\0') || text.contains("\\\"") {
        return Err(invalid("Ambiguous descriptor quoting"));
    }
    let mut input = text.trim_start_matches('\u{feff}');
    let mut location = None;
    loop {
        let key = token(&mut input)?;
        if key.is_empty() {
            break;
        }
        if !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') || token(&mut input)? != "="
        {
            return Err(invalid("Expected a descriptor assignment"));
        }
        let value = token(&mut input)?;
        if matches!(value, "" | "}" | "=") {
            return Err(invalid("Missing descriptor value"));
        }
        let key = key.to_ascii_lowercase();
        if matches!(key.as_str(), "path" | "archive") {
            if location.is_some() || value == "{" {
                return Err(invalid("Expected exactly one path or archive"));
            }
            let end = text.len() - input.len();
            location = Some((
                end - value.len()..end,
                value.trim_matches('"'),
                key == "archive",
            ));
        } else if key == "replace_path" {
            let relative = value.trim_matches('"');
            if relative == "{"
                || relative.starts_with('/')
                || !safe_path(relative.trim_end_matches('/'))
            {
                return Err(invalid("Expected a relative replace_path"));
            }
        } else if value == "{" {
            // Launcher tags and dependencies are flat lists of names.
            loop {
                match token(&mut input)? {
                    "}" => break,
                    "" | "{" | "=" => return Err(invalid("Malformed descriptor list")),
                    _ => {}
                }
            }
        }
    }
    let (span, value, archive) = location.ok_or_else(|| invalid("Missing mod path or archive"))?;
    let value = value.strip_suffix('/').unwrap_or(value);
    if !safe_path(value) {
        return Err(invalid("Unsafe mod content path"));
    }
    // Absolute Workshop paths often pass through Steam's directory aliases.
    let target = user.join(value).canonicalize()?;
    if Path::new(value).is_relative() && !target.starts_with(user) {
        return Err(invalid("Relative mod content escapes the user folder"));
    }
    let path = target
        .to_str()
        .filter(|s| safe_path(s))
        .ok_or_else(|| invalid("Unsafe resolved mod path"))?;
    let m = fs::metadata(&target)?;
    let correct_kind = if archive { m.is_file() } else { m.is_dir() };
    if user.starts_with(&target) || m.uid() != uid() || !correct_kind {
        return Err(invalid(
            "Expected a mod directory or archive owned by the current user",
        ));
    }
    let mut result = text.to_owned();
    result.replace_range(span, &format!("\"{path}\""));
    Ok((result, target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir()
                .join(format!("hoi4-playset-{}", super::super::nonce().unwrap()));
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            let root = root.canonicalize().unwrap();
            for name in ["mod", "mod/Local Mod", "Workshop", "userdata"] {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(root.join(name))
                    .unwrap();
            }
            Self(root)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn only_enabled_descriptors_are_rebased_in_order_and_originals_stay_intact() {
        let f = Fixture::new();
        let user = &f.0;
        let dst = user.join("userdata");
        let playset = user.join("dlc_load.json");
        let list = r#"{"enabled_mods":["mod/ugc_7.mod","mod/local.mod"],"disabled_dlcs":["dlc/example.dlc"]}"#;
        write_new(&playset, list.as_bytes()).unwrap();
        let local = "\u{feff}name=\"Mod #1\"\ntags={ \"History\" }\nreplace_path=\"common/ideas/\"\npath = \"mod/Local Mod\" # path=ignored\n";
        let workshop = format!(
            "path=\"{}\"\nremote_file_id=\"7\"\n",
            user.join("Workshop").display()
        );
        write_new(&user.join("mod/local.mod"), local.as_bytes()).unwrap();
        fs::set_permissions(
            user.join("mod/local.mod"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        write_new(&user.join("mod/ugc_7.mod"), workshop.as_bytes()).unwrap();
        write_new(&user.join("mod/off.mod"), b"invalid disabled descriptor").unwrap();
        Playset::read(Some(&playset)).unwrap().write(&dst).unwrap();
        assert_eq!(fs::read_to_string(&playset).unwrap(), list);
        assert_eq!(
            fs::read_to_string(user.join("mod/local.mod")).unwrap(),
            local
        );
        assert_eq!(
            fs::read_to_string(dst.join("mod/local.mod")).unwrap(),
            local.replace(
                "mod/Local Mod",
                user.join("mod/Local Mod").to_str().unwrap()
            )
        );
        assert_eq!(
            fs::read_to_string(dst.join("mod/ugc_7.mod")).unwrap(),
            workshop
        );
        assert!(!dst.join("mod/off.mod").exists());
        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(dst.join("dlc_load.json")).unwrap()).unwrap();
        assert_eq!(
            written,
            serde_json::from_str::<serde_json::Value>(list).unwrap()
        );
    }

    #[test]
    fn accept_owned_launcher_files_with_desktop_or_shared_mount_permissions() {
        let f = Fixture::new();
        let user = &f.0;
        let path = user.join("dlc_load.json");
        let descriptor = user.join("mod/local.mod");
        write_new(&path, br#"{"enabled_mods":["mod/local.mod"]}"#).unwrap();
        write_new(&descriptor, br#"path="mod/Local Mod""#).unwrap();
        for (file, folder) in [(0o664, 0o775), (0o777, 0o777)] {
            for name in [&path, &descriptor] {
                fs::set_permissions(name, fs::Permissions::from_mode(file)).unwrap();
            }
            fs::set_permissions(
                user.join("mod/Local Mod"),
                fs::Permissions::from_mode(folder),
            )
            .unwrap();
            let observed = Playset::read(Some(&path)).unwrap();
            assert_eq!(observed.load.enabled_mods, ["mod/local.mod"]);
            assert_eq!(observed.descriptors.len(), 1);
        }
    }

    #[test]
    fn missing_unsafe_or_ambiguous_mods_never_become_an_empty_playset() {
        let f = Fixture::new();
        let user = &f.0;
        let path = user.join("dlc_load.json");
        symlink(user.join("mod/local.mod"), user.join("mod/alias.mod")).unwrap();
        write_new(&user.join("mod/local.mod"), b"path=\"mod/Local Mod\"").unwrap();
        for entries in [
            vec!["mod/no.mod"],
            vec!["mod/alias.mod"],
            vec!["mod/../mod/local.mod"],
            vec!["/tmp/test.mod"],
            vec!["mod/local.mod", "mod/local.mod"],
        ] {
            fs::write(
                &path,
                serde_json::json!({"enabled_mods":entries}).to_string(),
            )
            .unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(Playset::read(Some(&path)).is_err());
        }
        for descriptor in [
            "path=missing",
            "path=\"mod/../mod/Local Mod\"",
            "path=mod archive=x",
            "path=mod path=mod",
            "name=only",
            "path=\"mod",
            "path=mod replace_path=../etc",
        ] {
            assert!(rewrite(descriptor, user).is_err(), "{descriptor}");
        }
        let dst = user.join("userdata");
        Playset::read(None).unwrap().write(&dst).unwrap();
        assert_eq!(
            fs::read_to_string(dst.join("dlc_load.json")).unwrap(),
            r#"{"disabled_dlcs":[],"enabled_mods":[]}"#
        );
        assert!(!dst.join("mod").exists());
    }
}
