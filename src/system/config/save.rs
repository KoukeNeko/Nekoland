//! Writing settings back: one line of the file changed, the rest and its comments kept.

use super::*;

pub(super) fn config_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
    Some(base.join("nekoland/config.toml"))
}

/// A file beside the configuration, for what Nekoland keeps between sessions.
pub fn config_file(name: &str) -> Option<PathBuf> {
    config_path().map(|path| path.with_file_name(name))
}

/// Writes the Dock's kept applications back to the configuration file.
pub fn save_dock(dock: &[String]) {
    let quoted: Vec<String> = dock.iter().map(|app_id| format!("{app_id:?}")).collect();
    if let Err(err) = save_setting("dock", &format!("dock = [{}]", quoted.join(", "))) {
        tracing::warn!("{err}");
    }
}

/// Writes the order of the menu bar's icons back to the configuration file.
pub fn save_menu_bar_order(order: &[String]) {
    let quoted: Vec<String> = order.iter().map(|name| format!("{name:?}")).collect();
    if let Err(err) = save_setting("menu_bar_order", &format!("menu_bar_order = [{}]", quoted.join(", "))) {
        tracing::warn!("{err}");
    }
}

/// Writes what starts at login back to the configuration file.
pub fn save_autostart(autostart: &[String]) {
    let quoted: Vec<String> = autostart.iter().map(|command| format!("{command:?}")).collect();
    if let Err(err) = save_setting("autostart", &format!("autostart = [{}]", quoted.join(", "))) {
        tracing::warn!("{err}");
    }
}

/// Writes the Dock's folders back to the configuration file.
pub fn save_stacks(stacks: &[Stack]) {
    if let Err(err) = save_setting("stacks", &stacks_line(stacks)) {
        tracing::warn!("{err}");
    }
}

pub(super) fn stacks_line(stacks: &[Stack]) -> String {
    let tables: Vec<String> = stacks
        .iter()
        .map(|stack| {
            format!(
                "{{ path = {:?}, sort = {:?}, show = {:?}, view = {:?} }}",
                stack.path,
                stack.sort.name(),
                stack.show.name(),
                stack.view.name()
            )
        })
        .collect();
    format!("stacks = [{}]", tables.join(", "))
}

/// Changes one setting, given as a line of TOML, for the settings application.
pub fn set(line: &str) -> Result<(), String> {
    let table: toml::Table = toml::from_str(line).map_err(|err| err.to_string())?;
    let mut keys = table.keys();
    match (keys.next(), keys.next()) {
        (Some(key), None) => {
            let Config { scale, display_scales, .. } = toml::from_str(line).map_err(|err| format!("{line}: {err}"))?;
            if !scale.into_iter().chain(display_scales.into_values()).all(usable_scale) {
                return Err(format!("{line}: a scale is from 0.5 to 4"));
            }
            save_setting(key, line)
        }
        _ => Err(format!("not one setting: {line}")),
    }
}

/// Takes the setting `key` out of the configuration file, back to its default.
pub fn unset(key: &str) -> Result<(), String> {
    save_setting(key.trim(), "")
}

/// Whether `changed`, which `with_setting` made line by line from `text`, differs from it in
/// `key` alone, set as `line` says; a file that was not TOML before is not compared.
pub(super) fn changes_only(text: &str, changed: &str, key: &str, line: &str) -> bool {
    let (Ok(mut old), Ok(mut new)) = (text.parse::<toml::Table>(), changed.parse::<toml::Table>()) else {
        return true;
    };
    let wanted = line.parse::<toml::Table>().ok().and_then(|mut table| table.remove(key));
    old.remove(key);
    new.remove(key) == wanted && old == new
}

/// Puts `line` in the configuration file in place of the setting `key`, or before its
/// first table, if the file still reads as a configuration with it.
// shortcut: edits the file as text, so a setting written across several lines other than
// one item per line is left as it is; a TOML writer if that comes up.
pub(super) fn save_setting(key: &str, line: &str) -> Result<(), String> {
    let path = config_path().ok_or("no home folder")?;
    let failed = |err: std::io::Error| format!("{}: {err}", path.display());
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(failed(err)),
    };
    let changed = with_setting(&text, key, line);
    let config = toml::from_str::<Config>(&changed).map_err(|err| format!("{line}: {err}"))?;
    if !line.is_empty() && unknown_keys(&changed, &config).iter().any(|unknown| unknown == key) {
        return Err(format!("{line}: no such setting"));
    }
    if !changes_only(&text, &changed, key, line) {
        return Err(format!("{line}: the configuration file could not be changed for it alone"));
    }
    write_whole(&path, &changed).map_err(failed)
}

/// Writes a file whole or not at all, to the file a link there points to, as one linked from
/// a dotfiles folder.
pub fn write_whole(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut partial = target.clone().into_os_string();
    partial.push(".partial");
    std::fs::create_dir_all(path.parent().unwrap_or(path))?;
    let mut file = std::fs::File::create(&partial)?;
    file.write_all(text.as_bytes())?;
    // The one there keeps who may read it.
    if let Ok(old) = std::fs::metadata(&target) {
        file.set_permissions(old.permissions())?;
    }
    std::fs::rename(&partial, &target)?;
    // Written to the disk on a thread, as a slow disk would hold up the frame each setting
    // changes in; ext4 and Btrfs put a file renamed over another on the disk before the
    // rename, for a power cut in between. The rename itself is there once its folder is.
    let folder = std::fs::File::open(target.parent().unwrap_or(&target))?;
    let spawned = std::thread::Builder::new().name("nekoland-sync".into()).spawn(move || {
        if let Err(err) = file.sync_all().and_then(|()| folder.sync_all()) {
            tracing::warn!("{}: {err}", target.display());
        }
    });
    if let Err(err) = spawned {
        tracing::warn!("not written to the disk yet: {err}");
    }
    Ok(())
}

/// The configuration text with its `key = [...]` setting, on one line or several, replaced,
/// or taken out for an empty `line`.
pub(super) fn with_setting(text: &str, key: &str, line: &str) -> String {
    let new = (!line.is_empty()).then(|| line.to_string());
    let mut out = Vec::new();
    let mut lines = text.lines();
    let mut replaced = false;
    while let Some(current) = lines.next() {
        // Top-level settings end where the first table starts.
        if !replaced && current.trim_start().starts_with('[') {
            out.extend(new.clone());
            replaced = true;
        }
        let (name, value) = current.split_once('=').unwrap_or((current, ""));
        if name.trim() == key && !replaced {
            // An array that goes on past this line ends at the line closing it: where what
            // was taken reads as a whole setting, with a comment after it or not.
            let mut setting = current.to_string();
            while value.trim_start().starts_with('[') && setting.parse::<toml::Table>().is_err() {
                match lines.next() {
                    Some(next) => {
                        setting.push('\n');
                        setting.push_str(next);
                    }
                    None => break,
                }
            }
            out.extend(new.clone());
            replaced = true;
        } else {
            out.push(current.to_string());
        }
    }
    if !replaced {
        out.extend(new);
    }
    out.join("\n") + "\n"
}

/// Text quoted for a shell, as one word.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}
