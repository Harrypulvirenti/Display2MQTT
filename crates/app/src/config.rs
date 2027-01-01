pub mod settings;
use crate::output::*;
use display2mqtt_core::*;
use serde_json::json;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

pub fn profile_title(c: &Config, key: &str) -> String {
    match c.profiles[key].display_name.as_deref() {
        Some(label) if label != key => format!("{key} — {label}"),
        _ => key.to_owned(),
    }
}

fn invalid(e: ConfigError) -> Problem {
    error(3, e.0)
}
pub fn load(path: &Path) -> Result<Config, Problem> {
    Config::parse(&fs::read_to_string(path).map_err(|_| error(3, "Cannot read configuration"))?)
        .map_err(invalid)
}

pub fn load_with_revision(path: &Path) -> Result<(Config, String), Problem> {
    let source = fs::read_to_string(path).map_err(|_| error(3, "Cannot read configuration"))?;
    Ok((
        Config::parse(&source).map_err(invalid)?,
        settings::revision(&source),
    ))
}

pub fn validated(path: &Path) -> Result<Config, Problem> {
    validate_mqtt(load(path)?)
}
fn validate_mqtt(cfg: Config) -> Result<Config, Problem> {
    if let Some(mqtt) = &cfg.mqtt {
        display2mqtt_mqtt::ClientOptions::validate_settings(mqtt).map_err(|e| error(3, e))?;
    }
    Ok(cfg)
}

fn section<'a>(doc: &'a mut DocumentMut, key: &str) -> Result<&'a mut Table, Problem> {
    doc.as_table_mut()
        .entry(key)
        .or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            Item::Table(t)
        })
        .as_table_mut()
        .ok_or_else(|| error(3, format!("Use [{key}] tables for capture")))
}
fn add_rule(
    doc: &mut DocumentMut,
    c: &mut Config,
    t: &Topology,
    o: &Output,
) -> Result<String, Problem> {
    let id = &o.identity;
    let tech = json!(id.technology);
    let tech = tech.as_str().unwrap();
    let base = if tech == "displayport" { "dp" } else { tech };
    let mut name = base.to_string();
    let mut n = 1;
    while c.displays.contains_key(name.as_str()) {
        n += 1;
        name = format!("{base}_{n}");
    }
    let alias = Alias::new(&name).map_err(invalid)?;
    let mut table = Table::new();
    table["technology"] = value(tech);
    if let Some(hw) = &id.hardware_id {
        table["hardware_id"] = value(hw);
    }
    let mut rule = DisplayRule {
        technology: Some(id.technology),
        hardware_id: id.hardware_id.clone(),
        ..Default::default()
    };
    c.displays.insert(alias.clone(), rule.clone());
    if resolve(c, t).is_err()
        && let Some(i) = id.connector_instance
    {
        table["connector_instance"] = value(i as i64);
        rule.connector_instance = Some(i);
        c.displays.insert(alias.clone(), rule.clone());
    }
    if resolve(c, t).is_err()
        && let Some(path) = &id.device_path
    {
        table["device_path"] = value(path);
        table["device_path"]
            .as_value_mut()
            .unwrap()
            .decor_mut()
            .set_suffix(
                " # Required to distinguish identical outputs. Changing port can change this path.",
            );
        rule.device_path = Some(path.clone());
        c.displays.insert(alias, rule);
    }
    resolve(c, t).map_err(|e| planning(e, t))?;
    section(doc, "displays")?[&name] = Item::Table(table);
    Ok(name)
}

fn entry(name: &str, a: &ActiveState, alone: bool) -> Table {
    let mut row = Table::new();
    let m = a.mode;
    row["display"] = value(name);
    row["primary"] = value(alone || a.primary);
    row["resolution"] = value(format!("{}x{}", m.resolution.width, m.resolution.height));
    row["refresh"] = value(m.refresh.to_string());
    let p = if alone {
        Position::default()
    } else {
        a.position
    };
    row["position"] = value([p.x as i64, p.y as i64].into_iter().collect::<Array>());
    if let Some(timing) = a.profile_timing() {
        let mut timing_table = Table::new();
        timing_table["resolution"] = row["resolution"].clone();
        timing_table["refresh"] = row["refresh"].clone();
        timing_table["value"] = value(timing.as_str());
        row["timing"] = Item::Table(timing_table);
    }
    row
}
// Edit matching fields in place so their keys, comments and positions survive.
fn update(table: &mut Table, key: &str, item: Item) {
    if let Some(old) = table.get_mut(key).and_then(Item::as_value_mut)
        && let Some(fresh) = item.as_value()
    {
        update_value(old, fresh);
    } else {
        table[key] = item;
    }
}

fn update_value(old: &mut toml_edit::Value, fresh: &toml_edit::Value) {
    if let (Some(old), Some(fresh)) = (old.as_inline_table_mut(), fresh.as_inline_table()) {
        old.retain(|key, _| fresh.contains_key(key));
        for (key, value) in fresh {
            if let Some(prev) = old.get_mut(key) {
                update_value(prev, value);
            } else {
                old.insert(key, value.clone());
            }
        }
        return;
    }
    if let (Some(old), Some(fresh)) = (old.as_array_mut(), fresh.as_array()) {
        for (i, v) in fresh.iter().enumerate() {
            if let Some(prev) = old.get_mut(i) {
                update_value(prev, v);
            } else {
                old.push(v.clone());
            }
        }
        while old.len() > fresh.len() {
            let removed = old.remove(old.len() - 1);
            // Keep comments attached to removed values as trailing comments.
            let mut comments = String::new();
            for part in [removed.decor().prefix(), removed.decor().suffix()]
                .into_iter()
                .flatten()
            {
                let text = part.as_str().unwrap_or_default();
                if text.contains('#') {
                    comments.push_str(text);
                }
            }
            if !comments.is_empty() {
                comments.push_str(old.trailing().as_str().unwrap_or_default());
                old.set_trailing(comments);
            }
        }
        if old.is_empty() {
            old.set_trailing_comma(false);
        }
        return;
    }
    let mut next = fresh.clone();
    *next.decor_mut() = old.decor().clone();
    *old = next;
}
fn refresh_row(old: &mut Table, new: Table) {
    if !new.contains_key("timing") {
        old.remove("timing");
    }
    for (key, item) in new {
        if let (Some(t), Some(fresh)) = (
            old.get_mut(&key).and_then(Item::as_table_mut),
            item.as_table(),
        ) {
            for (field, v) in fresh {
                update(t, field, v.clone());
            }
        } else {
            update(old, &key, item);
        }
    }
}
fn add_profile(
    doc: &mut DocumentMut,
    name: &str,
    outputs: &[(String, &Output)],
    only: Option<OutputKey>,
    force: bool,
    warnings: &mut Vec<String>,
) -> Result<(), Problem> {
    let profiles = section(doc, "profiles")?;
    if profiles.contains_key(name) && !force {
        return Err(error(3, "Profile exists. Use --force to replace it"));
    }
    let mut on = ArrayOfTables::new();
    let mut off = Array::new();
    for (alias, o) in outputs {
        if let Some(a) = &o.active
            && only.is_none_or(|k| k == o.key)
        {
            on.push(entry(alias, a, only.is_some()));
        } else {
            off.push(alias.as_str());
        }
    }
    let p = profiles
        .entry(name)
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(|| error(3, "Use a profile table for capture"))?;
    update(p, "unattended", value(false));
    let suffix = p["unattended"]
        .as_value()
        .unwrap()
        .decor()
        .suffix()
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_owned();
    if !suffix.contains("allow MQTT") {
        p["unattended"]
            .as_value_mut()
            .unwrap()
            .decor_mut()
            .set_suffix(format!(
                "{suffix} # Set true to allow MQTT to apply this profile."
            ));
    }
    for (key, len) in [("off", off.len()), ("on", on.len())] {
        let previous = p.get(key).and_then(|v| {
            v.as_array()
                .map(Array::len)
                .or_else(|| v.as_array_of_tables().map(ArrayOfTables::len))
        });
        if previous.is_some_and(|n| n != len) {
            warnings.push(format!(
                "profiles.{name}.{key} changed length. Review comments on the edited entries."
            ));
        }
    }
    update(p, "off", value(off));
    update(p, "other_displays", value("refuse"));
    if let Some(rows) = p.get_mut("on").and_then(Item::as_array_mut) {
        settings::capture_inline(rows, on)?;
    } else if let Some(old) = p.get_mut("on").and_then(Item::as_array_of_tables_mut) {
        // Reuse rows by alias first. Spare rows can retain their comments
        // and position when an output has been replaced by another one.
        let mut rows: Vec<_> = on.into_iter().collect();
        let mut spare = vec![];
        for (index, prev) in old.iter_mut().enumerate() {
            if let Some(i) = rows
                .iter()
                .position(|row| row["display"].as_str() == prev["display"].as_str())
            {
                refresh_row(prev, rows.remove(i));
            } else {
                spare.push(index);
            }
        }
        let mut rows = rows.into_iter();
        for index in spare.into_iter().rev() {
            if let Some(next) = rows.next_back() {
                refresh_row(old.get_mut(index).unwrap(), next);
            } else {
                old.remove(index);
            }
        }
        for row in rows {
            old.push(row);
        }
    } else {
        p["on"] = Item::ArrayOfTables(on);
    }
    Ok(())
}
pub fn capture(
    path: &Path,
    t: &Topology,
    target: Option<ProfileName>,
    display_name: Option<&str>,
    force: bool,
    dry_run: bool,
) -> Result<Report, Problem> {
    let original_meta = check_destination(path)?;
    let original = match fs::read_to_string(path) {
        Ok(_) if target.is_none() && !force => {
            return Err(error(3, "Configuration exists. Use --force to replace it"));
        }
        Ok(s) => Some(s),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return Err(error(3, "Cannot read configuration")),
    };
    let input = original.as_deref().unwrap_or("[displays]\n");
    let mut c = Config::parse(input).map_err(invalid)?;
    let mut doc = input
        .parse::<DocumentMut>()
        .map_err(|_| error(3, "Cannot edit configuration"))?;
    let resolved = resolve(&c, t).map_err(|e| planning(e, t))?;
    let mut outputs = vec![];
    let mut warnings = vec![];
    for o in &t.outputs {
        let alias = match resolved.iter().find(|(_, k)| **k == o.key) {
            Some((a, _)) => a.as_str().to_owned(),
            None => add_rule(&mut doc, &mut c, t, o)?,
        };
        let warning = format!("{alias} is off. Timing unknown, rerun with it on.");
        if o.active.is_none() {
            let table = section(&mut doc, "displays")?[&alias]
                .as_table_mut()
                .ok_or_else(|| error(3, "Use display tables for capture"))?;
            let prefix = table
                .decor()
                .prefix()
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_owned();
            if !prefix.contains(&warning) {
                table
                    .decor_mut()
                    .set_prefix(format!("{prefix}\n# {warning}\n"));
            }
            warnings.push(warning);
        } else {
            if let Some(table) = section(&mut doc, "displays")?
                .get_mut(&alias)
                .and_then(Item::as_table_mut)
                && let Some(prefix) = table.decor().prefix().and_then(|s| s.as_str())
            {
                let prefix = prefix.replace(&format!("# {warning}\n"), "");
                table.decor_mut().set_prefix(prefix);
            }
            if o.active.as_ref().is_some_and(ActiveState::reports_custom) {
                warnings.push(format!("{alias} uses custom scaling. Windows may change it. Test this profile before unattended use."));
            }
            if o.active.as_ref().is_some_and(|a| a.timing.is_none()) {
                warnings.push(format!("{alias} has no timing available"));
            }
        }
        outputs.push((alias, o));
    }
    if t.active().next().is_none() {
        return Err(error(4, "No active display to capture"));
    }
    let name = target.as_ref().map_or("current", ProfileName::as_str);
    add_profile(&mut doc, name, &outputs, None, force, &mut warnings)?;
    if let Some(label) = display_name {
        update(
            doc["profiles"][name].as_table_mut().unwrap(),
            "display_name",
            value(label),
        );
    }
    if target.is_none() {
        let title = if outputs.iter().all(|(_, o)| o.active.is_some())
            && outputs.len() == c.displays.len()
        {
            "All displays"
        } else {
            "Active displays"
        };
        let mut proposals = Vec::new();
        if !c.profiles.contains_key(name) {
            proposals.push((name.to_owned(), title.to_owned()));
        }
        for (alias, o) in &outputs {
            if o.active.is_some() {
                add_profile(
                    &mut doc,
                    &format!("{alias}_only"),
                    &outputs,
                    Some(o.key),
                    force,
                    &mut warnings,
                )?;
                let key = format!("{alias}_only");
                if !c.profiles.contains_key(key.as_str()) {
                    let tech = o.identity.technology;
                    let kind = match tech {
                        Technology::DisplayPort => "DisplayPort",
                        Technology::Hdmi => "HDMI",
                        Technology::Dvi => "DVI",
                        Technology::Vga => "VGA",
                        Technology::Internal => "Internal",
                        _ => alias,
                    };
                    let distinct = outputs
                        .iter()
                        .filter(|(_, other)| other.identity.technology == tech)
                        .count()
                        == 1;
                    let label = if distinct { kind } else { alias };
                    proposals.push((key, format!("{label} only")));
                }
            }
        }
        let profiles = section(&mut doc, "profiles")?;
        let mut used = std::collections::HashSet::new();
        for (key, profile) in profiles.iter() {
            used.insert(key.to_lowercase());
            if let Some(label) = profile.get("display_name").and_then(Item::as_str) {
                used.insert(label.to_lowercase());
            }
        }
        for (key, base) in proposals {
            // Generated titles and aliases are ASCII. Reserve room for the suffix.
            for number in 1.. {
                let suffix = if number == 1 {
                    String::new()
                } else {
                    format!(" {number}")
                };
                let stem = &base[..base.len().min(64 - suffix.len())];
                let label = format!("{}{suffix}", stem.trim_end());
                if used.insert(label.to_lowercase()) {
                    profiles[&key]["display_name"] = value(label);
                    break;
                }
            }
        }
    }
    let text = render(&doc, input);
    let result = Config::parse(&text).map_err(invalid)?;
    let profile = ProfileName::new(name).map_err(invalid)?;
    if plan(&result, &profile, t).map_err(|e| planning(e, t))? != PlanDecision::NoChange {
        return Err(error(3, "Capture differs from current layout"));
    }
    if dry_run {
        return Ok(settings::preview(&doc, &result));
    }
    let mut previously_allowed = false;
    for (name, old) in &c.profiles {
        if old.unattended && !result.profiles.get(name).is_some_and(|p| p.unattended) {
            previously_allowed = true;
            warnings.push(format!(
                "Capture removed MQTT approval for {}. Restart the daemon to revoke access.",
                name.as_str()
            ));
        }
    }
    if !publish(
        path,
        original.as_deref(),
        original_meta.as_ref(),
        text.as_bytes(),
        force,
        &[],
    )?
    .verified
    {
        warnings.push(UNVERIFIED.into());
    }
    for w in &warnings {
        diagnostic(w);
    }
    let mut data = json!({"profile":name,"path":path.to_string_lossy(),"warnings":warnings});
    if target.is_some() {
        data["revision"] = json!(settings::revision(&text));
    }
    if previously_allowed {
        data["previously_allowed"] = json!(true);
    }
    Ok(Report::new(
        format!("Captured {name} in {}", path.display()),
        data,
    ))
}

fn render(doc: &DocumentMut, source: &str) -> String {
    let mut text = doc.to_string();
    if source.starts_with('\u{feff}') && !text.starts_with('\u{feff}') {
        text.insert(0, '\u{feff}');
    }
    if source.contains("\r\n") && !source.replace("\r\n", "").contains('\n') {
        text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    text
}

fn io_problem(e: io::Error) -> Problem {
    error(3, format!("Cannot publish configuration ({:?})", e.kind()))
}

pub(crate) fn redirected(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT, including junctions and symlinks.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

fn check_destination(path: &Path) -> Result<Option<fs::Metadata>, Problem> {
    let mut original = None;
    for component in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let meta = match fs::symlink_metadata(component) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(io_problem(e)),
        };
        if redirected(&meta) {
            let real = fs::canonicalize(component)
                .or_else(|_| {
                    fs::read_link(component)
                        .map(|p| component.parent().unwrap_or(Path::new("")).join(p))
                })
                .map_err(|_| {
                    error(
                        3,
                        "Cannot resolve linked configuration. Pass the real file with --config",
                    )
                })?;
            let real = if path == component {
                real
            } else {
                real.join(path.strip_prefix(component).unwrap())
            };
            return Err(error(
                3,
                format!(
                    "Cannot write through a link or reparse point. Pass the real file with --config {}",
                    real.display()
                ),
            ));
        }
        if component == path {
            original = Some(meta);
        }
    }
    Ok(original)
}

fn create_private(
    path: &Path,
    _source: &Path,
    original: Option<&fs::Metadata>,
) -> io::Result<fs::File> {
    let mut options = fs::File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mode = original.map_or(0o600, |m| m.permissions().mode() & 0o600);
        options.mode(mode);
    }
    #[cfg(windows)]
    if original.is_some() {
        return display2mqtt_windows::create_like(path, _source);
    }
    options.create_new(true).write(true).open(path)
}

// The second result is permission to consider the exact spelling for pruning.
pub(crate) fn backup_number(file: &[u8], prefix: &[u8], fold_case: bool) -> Option<(u64, bool)> {
    let end = file.iter().rposition(|b| *b == b'.')? + 1;
    let (base, suffix) = file.split_at(end);
    if suffix.starts_with(b"0") || !suffix.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let exact = base == prefix;
    if !exact
        && (!fold_case
            || (!base.eq_ignore_ascii_case(prefix)
                && std::str::from_utf8(base).ok()?.to_uppercase()
                    != std::str::from_utf8(prefix).ok()?.to_uppercase()))
    {
        return None;
    }
    Some((std::str::from_utf8(suffix).ok()?.parse().ok()?, exact))
}

#[test]
fn backup_case_only_affects_numbering() {
    let prefix = "écran.toml.bak.".as_bytes();
    let name = "ÉCRAN.toml.bak.42".as_bytes();
    assert_eq!(backup_number(name, prefix, false), None);
    assert_eq!(backup_number(name, prefix, true), Some((42, false)));
    assert_eq!(
        backup_number("écran.toml.bak.42".as_bytes(), prefix, true),
        Some((42, true))
    );
}

// Reserve .bak forever. Numbered siblings use a high-water mark, so after
// pruning a gap cannot make the most recent copy look like the oldest.
fn backup(path: &Path, old: &str, meta: &fs::Metadata) -> io::Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(".bak");
    let first = PathBuf::from(name);
    let mut prefix = first
        .file_name()
        .ok_or(io::ErrorKind::InvalidInput)?
        .to_owned();
    prefix.push(".");
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut numbered = Vec::new();
    let prefix = prefix.as_encoded_bytes();
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        let file = entry.file_name();
        let Some((n, exact)) = backup_number(file.as_encoded_bytes(), prefix, cfg!(windows)) else {
            continue;
        };
        let candidate = entry.path();
        if regular_backup(&candidate) {
            numbered.push((n, candidate, exact));
        }
    }
    numbered.sort_unstable_by_key(|(n, _, _)| *n);
    // Find the highest available successor. If MAX is occupied, skip
    // the entire saturated tail before spending any collision retries.
    let mut ceiling = u64::MAX;
    let mut next = 1;
    for &(n, _, _) in numbered.iter().rev() {
        if n > ceiling {
            continue;
        }
        if n < ceiling {
            next = n + 1;
            break;
        }
        ceiling -= 1;
    }
    let (destination, mut f, keep) = match create_private(&first, path, Some(meta)) {
        Ok(f) => (first, f, 9),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let (dest, file) = numbered_backup(&first, path, meta, next)?;
            (dest, file, 8)
        }
        Err(e) => return Err(e),
    };
    let result = f.write_all(old.as_bytes()).and_then(|_| f.sync_all());
    drop(f);
    if let Err(e) = result {
        let _ = fs::remove_file(destination);
        return Err(e);
    }
    // A failed cleanup leaves an extra copy. Never follow a redirected
    // ancestor or count a directory or link against the retention budget.
    // Only the exact spelling qualifies for pruning, even on Windows.
    for (_, candidate, _) in numbered
        .into_iter()
        .rev()
        .filter(|(_, p, exact)| *exact && regular_backup(p))
        .skip(keep)
    {
        let _ = fs::remove_file(candidate);
    }
    Ok(())
}

// A case-insensitive volume or a competing creator may already own the
// candidate. Never overwrite it. Wrap to one if a suffix exhausts u64.
fn numbered_backup(
    first: &Path,
    path: &Path,
    meta: &fs::Metadata,
    mut n: u64,
) -> io::Result<(PathBuf, fs::File)> {
    for attempt in 0..256 {
        if attempt > 0 {
            n = n.checked_add(1).unwrap_or(1);
        }
        let mut name = first.as_os_str().to_owned();
        name.push(format!(".{n}"));
        let dest = PathBuf::from(name);
        // Skip links and directories too, even if opening one would give
        // access denied rather than AlreadyExists on this platform.
        if dest.symlink_metadata().is_ok() {
            continue;
        }
        match create_private(&dest, path, Some(meta)) {
            Ok(f) => return Ok((dest, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("Too many occupied backup names"))
}

fn regular_backup(path: &Path) -> bool {
    path.ancestors()
        .filter(|p| !p.as_os_str().is_empty())
        .all(|p| {
            let Ok(m) = p.symlink_metadata() else {
                return false;
            };
            if redirected(&m) {
                return false;
            }
            if p != path {
                return m.is_dir();
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if m.nlink() != 1 {
                    return false;
                }
            }
            m.is_file()
        })
}

const UNVERIFIED: &str =
    "Settings saved. Could not verify the file permissions. Check them before sharing the file.";
const CHANGED: &str = "The configuration changed. Reload it before saving.";
fn copy_problem(e: io::Error) -> Problem {
    if e.kind() == io::ErrorKind::Unsupported {
        return error(
            3,
            "The settings file was not changed. The settings file is encrypted or its access rules do not match its folder. Keep the original. If encryption is not required, use --config with a new file in a private folder after checking who can access it.",
        );
    }
    io_problem(e)
}

fn reserve(
    path: &Path,
    create: impl FnOnce(&Path) -> io::Result<fs::File>,
) -> Result<(PathBuf, fs::File), Problem> {
    // Reserve a single sibling name across writers, even across a rename.
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".display2mqtt.tmp");
    let tmp = PathBuf::from(tmp);
    let file = create(&tmp).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => error(3, format!(
            "Staging file {} exists. Check for an active writer before moving the leftover file aside and retrying.",
            tmp.display()
        )),
        _ => copy_problem(e),
    })?;
    Ok((tmp, file))
}

#[test]
fn unsupported_settings_explain_how_to_keep_access_private() {
    let failure = reserve(Path::new("settings"), |_| {
        Err(io::ErrorKind::Unsupported.into())
    })
    .unwrap_err();
    assert_eq!(failure.1, copy_problem(io::ErrorKind::Unsupported.into()).1);
    for advice in [
        "encrypted",
        "folder",
        "The settings file was not changed.",
        "--config",
        "private",
    ] {
        assert!(failure.1.contains(advice), "{}", failure.1);
    }
}

#[cfg(any(windows, test, feature = "sim"))]
fn replacement_pause(
    refusal: &io::Error,
    elapsed: std::time::Duration,
) -> Option<std::time::Duration> {
    use std::time::Duration;
    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
    // A synthetic PermissionDenied (e.g. read-only) has no Windows code.
    if !matches!(refusal.raw_os_error(), Some(5 | 32 | 33)) {
        return None;
    }
    let remaining = Duration::from_secs(2).saturating_sub(elapsed);
    // Zero means contention exhausted the budget. Other errors return None.
    Some(remaining.min(Duration::from_millis(25)))
}

#[test]
fn replacement_wait_is_short_and_only_for_windows_contention() {
    use std::time::Duration;
    for code in [5, 32, 33] {
        let refusal = io::Error::from_raw_os_error(code);
        assert_eq!(
            replacement_pause(&refusal, Duration::ZERO),
            Some(Duration::from_millis(25))
        );
        assert_eq!(
            replacement_pause(&refusal, Duration::from_millis(1999)),
            Some(Duration::from_millis(1))
        );
        assert_eq!(
            replacement_pause(&refusal, Duration::from_secs(2)),
            Some(Duration::ZERO)
        );
    }
    for code in [2, 3, 80, 112, 183] {
        assert_eq!(
            replacement_pause(&io::Error::from_raw_os_error(code), Duration::ZERO),
            None
        );
    }
    assert_eq!(
        replacement_pause(&io::ErrorKind::PermissionDenied.into(), Duration::ZERO),
        None
    );
}

pub(super) const REFUSED: &str = "Settings not saved. Windows refused to replace the file. Close any program using it, check your permissions and try again.";

#[cfg(any(windows, test, feature = "sim"))]
fn replace_staged(
    path: &Path,
    tmp: &Path,
    old: &[u8],
    metadata: &fs::Metadata,
    candidate: &[u8],
    cleared: &crate::password::Cleared,
    mut replace: impl FnMut() -> io::Result<bool>,
) -> Result<bool, Problem> {
    let start = std::time::Instant::now();
    loop {
        // The Windows helper checks owner and access rules on each call.
        // Both Ok variants mean the rename happened. Never touch tmp again.
        let refusal = match replace() {
            Ok(verified) => return Ok(verified),
            Err(e) => e,
        };
        #[cfg(feature = "sim")]
        if std::env::var("DISPLAY2MQTT_SIM_FAULT").as_deref() == Ok("trace-replacement") {
            diagnostic(&format!(
                "replace_config refused: {:?}",
                refusal.raw_os_error()
            ));
        }
        let pause = replacement_pause(&refusal, start.elapsed());
        if let Some(wait) = pause
            && !wait.is_zero()
        {
            std::thread::sleep(wait);
        }

        // Even a non-retryable error can arrive after the rename took effect.
        let uncertain = || {
            error(
                3,
                format!(
                    "Could not confirm whether the settings were saved. Check them before saving again. Keep {} and any staging file at {}.",
                    path.display(),
                    tmp.display()
                ),
            )
        };
        let current = check_destination(path)
            .ok()
            .flatten()
            .ok_or_else(uncertain)?;
        let contents = fs::read(path).map_err(|_| uncertain())?;
        let stage = check_destination(tmp);
        if contents == candidate && matches!(stage, Ok(None)) {
            return Ok(false);
        }
        // Exact bytes include everything covered by the settings revision.
        if current.permissions() != metadata.permissions() || contents != old {
            return Err(uncertain());
        }
        let retained = || {
            error(
                3,
                format!(
                    "Settings not saved ({:?}). Check the original at {} and the staging file at {} before retrying.",
                    refusal.kind(),
                    path.display(),
                    tmp.display()
                ),
            )
        };
        let intact = stage.is_ok_and(|m| m.is_some_and(|m| m.is_file()))
            && fs::read(tmp).is_ok_and(|bytes| bytes == candidate);
        if intact && pause.is_some_and(|p| !p.is_zero()) {
            continue;
        }
        // Only a confirmed old destination permits rollback. Keep the
        // reservation until every restoration has been attempted.
        let restored = cleared.restore();
        if intact && pause.is_some() {
            let cleanup = fs::remove_file(tmp);
            restored?;
            cleanup.map_err(|_| retained())?;
            return Err(error(3, REFUSED));
        }
        restored?;
        return Err(retained());
    }
}

#[cfg(test)]
fn replacement_fixture(name: &str) -> (PathBuf, PathBuf, fs::Metadata) {
    let dir = std::env::current_exe()
        .unwrap()
        .with_extension(format!("{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("config");
    let tmp = dir.join("stage");
    fs::write(&path, "original").unwrap();
    fs::write(&tmp, "ours").unwrap();
    let meta = fs::metadata(&path).unwrap();
    (path, tmp, meta)
}

#[test]
fn replacement_error_after_rename_is_saved_but_unverified() {
    let (path, tmp, meta) = replacement_fixture("renamed");
    let result = replace_staged(
        &path,
        &tmp,
        b"original",
        &meta,
        b"ours",
        &Default::default(),
        || {
            fs::rename(&tmp, &path).unwrap();
            Err(io::Error::other("late error"))
        },
    );
    assert_eq!(fs::read(&path).unwrap(), b"ours");
    assert!(!tmp.try_exists().unwrap());
    fs::remove_file(&path).unwrap();
    fs::remove_dir(path.parent().unwrap()).unwrap();
    assert_eq!(result.map_err(|e| e.1), Ok(false));
}

#[test]
fn replacement_error_with_unreadable_destination_is_uncertain() {
    let (path, tmp, meta) = replacement_fixture("unreadable");
    let moved = path.with_extension("moved");
    let failure = replace_staged(
        &path,
        &tmp,
        b"original",
        &meta,
        b"ours",
        &Default::default(),
        || {
            // A directory makes reading fail even under a privileged test account.
            fs::rename(&path, &moved).unwrap();
            fs::create_dir(&path).unwrap();
            Err(io::Error::from_raw_os_error(5))
        },
    )
    .unwrap_err();
    assert_eq!(fs::read(&tmp).unwrap(), b"ours");
    assert_eq!(fs::read(&moved).unwrap(), b"original");
    fs::remove_file(moved).unwrap();
    fs::remove_file(&tmp).unwrap();
    fs::remove_dir(&path).unwrap();
    fs::remove_dir(path.parent().unwrap()).unwrap();
    assert!(
        failure
            .1
            .contains("Could not confirm whether the settings were saved"),
        "{}",
        failure.1
    );
    assert!(failure.1.contains("Check them before saving again"));
    assert!(!failure.1.contains("Settings not saved"));
}

#[test]
fn refused_replacement_only_discards_its_unchanged_candidate() {
    let (path, tmp, meta) = replacement_fixture("save");
    let attempt = |replace: &mut dyn FnMut() -> io::Result<bool>| {
        replace_staged(
            &path,
            &tmp,
            b"original",
            &meta,
            b"ours",
            &Default::default(),
            replace,
        )
    };
    let mut refused = || Err(io::Error::from_raw_os_error(5));
    let failure = attempt(&mut || {
        assert_eq!(fs::read(&tmp).unwrap(), b"ours");
        fs::write(&tmp, "other").unwrap();
        refused()
    })
    .unwrap_err();
    assert!(failure.1.contains(&*tmp.to_string_lossy()));
    assert_eq!(fs::read(&tmp).unwrap(), b"other");
    fs::write(&tmp, "ours").unwrap();
    let failure = attempt(&mut || Err(io::Error::other("access rules changed"))).unwrap_err();
    assert!(failure.1.contains(&*tmp.to_string_lossy()));
    assert_eq!(fs::read(&tmp).unwrap(), b"ours");
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Even with matching bytes, a reader can deny deletion of the stage.
        let reader = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(&tmp)
            .unwrap();
        let failure = attempt(&mut refused).unwrap_err();
        drop(reader);
        assert!(failure.1.contains(&*path.to_string_lossy()));
        assert!(failure.1.contains(&*tmp.to_string_lossy()));
        assert_eq!(fs::read(&tmp).unwrap(), b"ours");
    }
    let failure = attempt(&mut refused).unwrap_err();
    assert_eq!(
        failure.1,
        "Settings not saved. Windows refused to replace the file. Close any program using it, check your permissions and try again."
    );
    assert!(!tmp.try_exists().unwrap());
    assert_eq!(fs::read(&path).unwrap(), b"original");
    fs::remove_file(&path).unwrap();
    fs::remove_dir(path.parent().unwrap()).unwrap();
}

struct Published {
    verified: bool,
    password_cleared: bool,
}

fn publish(
    path: &Path,
    original: Option<&str>,
    meta: Option<&fs::Metadata>,
    bytes: &[u8],
    save_backup: bool,
    clear: &[&str],
) -> Result<Published, Problem> {
    let password_only = !clear.is_empty() && original.map(str::as_bytes) == Some(bytes);
    let recheck = || match (original, meta, check_destination(path)) {
        (None, None, Ok(None)) => Ok(()),
        (Some(old), Some(expected), Ok(Some(current)))
            if current.permissions() == expected.permissions()
                && fs::read(path).is_ok_and(|data| data == old.as_bytes()) =>
        {
            Ok(())
        }
        _ => Err(error(3, CHANGED)),
    };
    let mut cleared = crate::password::Cleared::default();
    #[cfg(windows)]
    if meta.is_some_and(|m| m.permissions().readonly()) {
        return Err(error(
            3,
            "Settings not saved. The configuration is read-only.",
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| error(3, "Invalid config path"))?;
    fs::create_dir_all(parent).map_err(io_problem)?;
    let (tmp, mut file) = reserve(path, |tmp| {
        // The metadata lookup and the read are separate. Never stage bytes
        // from an existing file under a new file's inherited permissions.
        #[cfg(windows)]
        if original.is_some() {
            return display2mqtt_windows::create_stage(tmp, path);
        }
        create_private(tmp, path, meta)
    })?;
    #[cfg(any(windows, feature = "sim"))]
    let mut replacing = false;
    let result = (|| {
        file.write_all(bytes).map_err(io_problem)?;
        file.sync_all().map_err(io_problem)?;
        drop(file);
        // A busy or unreadable password store must leave backups untouched.
        cleared = crate::password::Cleared::reserve(clear, recheck)?;
        if save_backup
            && !password_only
            && let Some((old, metadata)) = original.zip(meta)
        {
            recheck()?;
            backup(path, old, metadata).map_err(copy_problem)?;
        }
        // The lock wait or backup may have outlasted the original revision.
        // This includes a first save whose destination must still be absent.
        recheck()?;
        cleared.clear()?;
        if password_only {
            return Ok(true);
        }
        if let Some((old, _metadata)) = original.zip(meta) {
            #[cfg(feature = "sim")]
            match std::env::var("DISPLAY2MQTT_SIM_FAULT").as_deref() {
                Ok("refuse-replace" | "fail-restore") => {
                    replacing = true;
                    return replace_staged(
                        path,
                        &tmp,
                        old.as_bytes(),
                        _metadata,
                        bytes,
                        &cleared,
                        || Err(io::Error::from_raw_os_error(5)),
                    );
                }
                Ok("observe-clear") => {
                    let dir = crate::sim::open(false, false)?.dir;
                    assert!(
                        clear
                            .iter()
                            .all(|id| !dir.join(format!("test-password-{id}")).exists())
                    );
                }
                _ => {}
            }
            #[cfg(windows)]
            {
                replacing = true;
                replace_staged(
                    path,
                    &tmp,
                    old.as_bytes(),
                    _metadata,
                    bytes,
                    &cleared,
                    || display2mqtt_windows::replace_config(path, &tmp),
                )
            }
            #[cfg(not(windows))]
            {
                if let Err(e) = fs::rename(&tmp, path) {
                    if fs::read(path).is_ok_and(|contents| contents == old.as_bytes()) {
                        cleared.restore()?;
                    }
                    return Err(io_problem(e));
                }
                Ok(true)
            }
        } else {
            // Link only the new staged contents, never the old config.
            if let Err(e) = fs::hard_link(&tmp, path) {
                if matches!(path.try_exists(), Ok(false)) {
                    cleared.restore()?;
                }
                return Err(io_problem(e));
            }
            Ok(true)
        }
    })();
    #[cfg(feature = "sim")]
    let result = result.map(|verified| {
        verified
            && (original.is_none()
                || std::env::var("DISPLAY2MQTT_SIM_FAULT").as_deref() != Ok("verification-failed"))
    });
    let result = result.map(|verified| Published {
        verified,
        password_cleared: cleared.removed(),
    });
    #[cfg(any(windows, feature = "sim"))]
    if replacing {
        return result;
    }
    // Successful rename consumed our staging name. A subsequent writer
    // may already own it.
    if original.is_none() || result.is_err() || password_only {
        let _ = fs::remove_file(tmp);
    }
    result
}
