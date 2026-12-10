//! The desktop from the keyboard and its menus: moving the choice, renaming, pasting, and the
//! commands the menus run.

use super::*;

impl Nekoland {
    /// A key while the desktop has the keyboard: no window has it, and something on the
    /// desktop is chosen or being renamed. Returns whether it was taken.
    pub fn desktop_key(&mut self, modifiers: &ModifiersState, sym: Keysym, typed: Option<char>) -> bool {
        let plain = !(modifiers.ctrl || modifiers.alt || modifiers.logo);
        if self.desktop.renaming.is_some() {
            return plain && self.rename_key(sym, typed);
        }
        let free = self
            .seat
            .get_keyboard()
            .is_some_and(|keyboard| keyboard.current_focus().is_none());
        if !free || self.desktop.items.is_empty() {
            return false;
        }
        let chosen = self.desktop.selected.clone();
        // Ctrl too, as Linux programs copy and paste with it and no window takes it here.
        let command_key = (modifiers.logo || modifiers.ctrl) && !modifiers.alt && !modifiers.shift;
        let command = match sym {
            Keysym::n if modifiers.logo && modifiers.shift => DesktopCommand::NewFolder,
            Keysym::Escape if plain && self.desktop.looking => DesktopCommand::QuickLook,
            Keysym::v if command_key => DesktopCommand::Paste,
            Keysym::Up | Keysym::Down | Keysym::Left | Keysym::Right if plain => {
                self.move_choice(sym);
                return true;
            }
            _ if chosen.is_empty() => return false,
            // Only once something is chosen: Super A with nothing chosen shows the apps.
            Keysym::a if command_key => DesktopCommand::SelectAll,
            Keysym::space if plain => DesktopCommand::QuickLook,
            Keysym::y if command_key => DesktopCommand::QuickLook,
            Keysym::c if command_key => DesktopCommand::Copy(chosen),
            Keysym::d if command_key => DesktopCommand::Duplicate(chosen),
            // Super Shift O is 截圖's text recognition.
            Keysym::o if modifiers.logo && !modifiers.shift => DesktopCommand::Open(chosen),
            Keysym::Down if modifiers.logo => DesktopCommand::Open(chosen),
            Keysym::i if modifiers.logo => DesktopCommand::Info(chosen),
            Keysym::BackSpace if modifiers.logo => DesktopCommand::Trash(chosen),
            Keysym::Delete if plain => DesktopCommand::Trash(chosen),
            Keysym::Return | Keysym::KP_Enter | Keysym::F2 if plain && chosen.len() == 1 => {
                DesktopCommand::Rename(chosen[0].clone())
            }
            _ => match typed.filter(|character| plain && !character.is_control()) {
                Some(character) => {
                    self.choose_by_name(character);
                    return true;
                }
                None => return false,
            },
        };
        self.run_desktop_command(command);
        true
    }

    /// The arrows move the choice to the next item that way, or choose the first.
    pub(super) fn move_choice(&mut self, sym: Keysym) {
        let items = &self.desktop.items;
        let current = self
            .desktop
            .selected
            .last()
            .and_then(|path| items.iter().find(|(item, _)| item.path == *path));
        let next = match current {
            None => items.first(),
            Some((_, from)) => {
                let (dx, dy) = match sym {
                    Keysym::Up => (0, -CELL_HEIGHT),
                    Keysym::Down => (0, CELL_HEIGHT),
                    Keysym::Left => (-CELL_WIDTH, 0),
                    _ => (CELL_WIDTH, 0),
                };
                let to = from.loc + Point::from((dx, dy));
                items.iter().find(|(_, rect)| rect.loc == to)
            }
        };
        if let Some((item, _)) = next {
            self.desktop.selected = vec![item.path.clone()];
        }
    }

    /// Typing a letter chooses the first item whose name starts with it.
    pub(super) fn choose_by_name(&mut self, character: char) {
        let typed = character.to_lowercase().to_string();
        if let Some((item, _)) = self
            .desktop
            .items
            .iter()
            .find(|(item, _)| item.name.to_lowercase().starts_with(&typed))
        {
            self.desktop.selected = vec![item.path.clone()];
        }
    }

    /// A key while a name is typed: Return keeps it, Escape leaves the name as it was.
    pub fn rename_key(&mut self, sym: Keysym, typed: Option<char>) -> bool {
        let Some(rename) = self.desktop.renaming.as_mut() else {
            return false;
        };
        match sym {
            Keysym::Return | Keysym::KP_Enter => self.end_rename(),
            Keysym::Escape => {
                self.desktop.renaming = None;
                self.desktop.candidates = None;
            }
            _ if rename.key(sym) => {}
            _ => {
                if let Some(character) = typed.filter(|character| !character.is_control()) {
                    rename.insert(&character.to_string());
                }
            }
        }
        true
    }

    /// Text the input method put in the name being typed.
    pub fn rename_commit(&mut self, text: &str) {
        if let Some(rename) = self.desktop.renaming.as_mut() {
            rename.insert(text);
        }
    }

    /// Gives the item the name typed, unless it is empty, unchanged or taken.
    pub fn end_rename(&mut self) {
        let Some(rename) = self.desktop.renaming.take() else {
            return;
        };
        self.desktop.candidates = None;
        let name = rename.text.trim();
        let unchanged = rename.path.file_name().is_some_and(|old| old == name);
        if name.is_empty() || unchanged || name.contains('/') {
            return;
        }
        // shortcut: a taken or refused name is only logged, as the Mac's alert is not
        // drawn; add one if renaming over an existing name turns out to matter.
        match gio::File::for_path(&rename.path).set_display_name(name, gio::Cancellable::NONE) {
            Ok(renamed) => {
                self.desktop.selected = renamed.path().into_iter().collect();
                if let (Some(places), Some(old)) = (self.desktop.places.as_mut(), rename.path.file_name()) {
                    if let Some(cell) = places.remove(&*old.to_string_lossy()) {
                        places.insert(name.to_string(), cell);
                        write_places(places);
                        self.desktop.checked = None;
                    }
                }
            }
            Err(err) => tracing::warn!("{}: {err}", rename.path.display()),
        }
    }

    pub(super) fn desktop_menu(&self) -> Vec<Entry> {
        let sort = self.config.desktop_sort;
        let free = self.config.desktop_free;
        let sorts = [
            (Sort::Name, "名稱"),
            (Sort::Added, "加入日期"),
            (Sort::Modified, "修改日期"),
            (Sort::Created, "建立日期"),
            (Sort::Kind, "種類"),
        ]
        .into_iter()
        .map(|(by, label)| {
            Entry::item(label, Command::Desktop(DesktopCommand::Sort(by))).checked(!free && sort == by)
        });
        let sorts =
            std::iter::once(Entry::item("無", Command::Desktop(DesktopCommand::KeepPlaces)).checked(free))
                .chain(std::iter::once(Entry::separator()))
                .chain(sorts)
                .collect();
        vec![
            Entry::item("新增檔案夾", Command::Desktop(DesktopCommand::NewFolder)).shortcut("Shift+Super+N"),
            Entry::separator(),
            Entry::item("貼上", Command::Desktop(DesktopCommand::Paste)).shortcut("Super+V"),
            Entry::separator(),
            Entry::submenu("排序方式", sorts),
            Entry::separator(),
            Entry::item("更改桌布⋯", Command::Desktop(DesktopCommand::Wallpaper)),
        ]
    }

    /// The menu for what is chosen: one item, or several together.
    pub(super) fn item_menu(&self) -> Vec<Entry> {
        let chosen = self.desktop.selected.clone();
        let command = |command: DesktopCommand| Command::Desktop(command);
        let mut entries =
            vec![Entry::item("打開", command(DesktopCommand::Open(chosen.clone()))).shortcut("Super+O")];
        if let [path] = chosen.as_slice() {
            let apps = open_with(path, &chosen);
            if !apps.is_empty() {
                entries.push(Entry::submenu("打開檔案的應用程式", apps));
            }
        }
        entries.extend([
            Entry::separator(),
            Entry::item("丟到垃圾桶", command(DesktopCommand::Trash(chosen.clone()))).shortcut("Delete"),
            Entry::separator(),
            Entry::item("取得資訊", command(DesktopCommand::Info(chosen.clone()))).shortcut("Super+I"),
        ]);
        if let [path] = chosen.as_slice() {
            entries.push(
                Entry::item("重新命名", command(DesktopCommand::Rename(path.clone()))).shortcut("Return"),
            );
            entries.push(Entry::item(
                "在檔案中顯示",
                command(DesktopCommand::Reveal(path.clone())),
            ));
        }
        entries.extend([
            Entry::item("製作複本", command(DesktopCommand::Duplicate(chosen.clone()))).shortcut("Super+D"),
            Entry::item("快速查看", command(DesktopCommand::QuickLook)).shortcut("Space"),
            Entry::separator(),
            Entry::item("拷貝", command(DesktopCommand::Copy(chosen))).shortcut("Super+C"),
        ]);
        entries
    }

    /// Files copied here, or copied or cut in a file manager, go into the Desktop folder.
    pub(super) fn paste_files(&self) {
        let Some(folder) = desktop_folder() else {
            return;
        };
        let copied = current_data_device_selection_userdata(&self.seat).and_then(|copied| copied.clone());
        if let Some(paths) = copied {
            copy_into(&paths, &folder);
            return;
        }
        for mime_type in [COPIED_FILES, URI_LIST] {
            let mut fds = [0; 2];
            if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
                tracing::warn!("pipe: {}", std::io::Error::last_os_error());
                return;
            }
            // SAFETY: pipe2 just made these two descriptors, which nothing else owns.
            let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
            match request_data_device_client_selection(&self.seat, mime_type.into(), write) {
                Err(SelectionRequestError::InvalidMimetype) => continue,
                Err(_) => return,
                Ok(()) => {}
            }
            // The program writes it when it reads its socket, after this frame's events go out.
            std::thread::spawn(move || {
                let mut text = String::new();
                if let Err(err) = std::fs::File::from(read).take(crate::dock::URI_LIST_LIMIT).read_to_string(&mut text) {
                    tracing::warn!("reading pasted files: {err}");
                }
                let paths = uri_paths(&text);
                if text.lines().next() == Some("cut") {
                    move_into(&paths, &folder);
                } else if !paths.is_empty() {
                    copy_into(&paths, &folder);
                }
            });
            return;
        }
    }

    /// What the menu bar's Edit menu copies, pastes and chooses while no window is in
    /// front: the desktop's files, if it shows any, as the Finder's does.
    pub(crate) fn desktop_edit_targets(&self) -> Option<&[PathBuf]> {
        (!self.desktop.items.is_empty()).then_some(self.desktop.selected.as_slice())
    }

    pub fn run_desktop_command(&mut self, command: DesktopCommand) {
        match command {
            DesktopCommand::Open(paths) => paths.iter().for_each(|path| open_path(path)),
            DesktopCommand::OpenWith(app_id, paths) => config::launch(&app_id, paths),
            DesktopCommand::Reveal(path) => reveal_path(&path),
            DesktopCommand::Trash(paths) => {
                config::trash(paths);
                self.desktop.selected.clear();
            }
            DesktopCommand::Info(paths) => ask_file_manager("ShowItemProperties", &paths),
            DesktopCommand::Rename(path) => {
                let Some((item, _)) = self.desktop.items.iter().find(|(item, _)| item.path == path) else {
                    return;
                };
                let text = item.name.clone();
                self.desktop.renaming = Some(Rename {
                    path: path.clone(),
                    caret: text.len(),
                    chosen: Some(stem_end(&text, item.is_dir)),
                    text,
                    preedit: String::new(),
                    ime_focused: false,
                });
                self.desktop.selected = vec![path];
                self.set_keyboard_focus(None);
            }
            DesktopCommand::Copy(paths) => {
                let mime_types: Vec<String> = [COPIED_FILES, URI_LIST, PLAIN_TEXT].map(String::from).into();
                if let Some(xwm) = self.xwm.as_mut() {
                    if let Err(err) = xwm.new_selection(SelectionTarget::Clipboard, Some(mime_types.clone()))
                    {
                        tracing::warn!("offering copied files to X11 programs: {err}");
                    }
                }
                set_data_device_selection(&self.display_handle, &self.seat, mime_types, Some(paths));
            }
            DesktopCommand::Paste => self.paste_files(),
            DesktopCommand::Duplicate(paths) => {
                for path in &paths {
                    if let Some(folder) = path.parent() {
                        copy_into(std::slice::from_ref(path), folder);
                    }
                }
            }
            DesktopCommand::QuickLook => self.desktop.looking = !self.desktop.looking,
            DesktopCommand::SelectAll => {
                self.desktop.selected = self
                    .desktop
                    .items
                    .iter()
                    .map(|(item, _)| item.path.clone())
                    .collect();
            }
            DesktopCommand::NewFolder => {
                let Some(folder) = desktop_folder() else {
                    return;
                };
                let path = new_folder_path(&folder);
                match std::fs::create_dir_all(&folder).and_then(|()| std::fs::create_dir(&path)) {
                    Ok(()) => self.desktop.selected = vec![path],
                    Err(err) => tracing::warn!("{}: {err}", path.display()),
                }
            }
            DesktopCommand::Sort(sort) => {
                self.config.desktop_sort = sort;
                self.config.desktop_free = false;
                let saved = config::set(&format!("desktop_sort = {:?}", sort.name()))
                    .and_then(|()| config::unset("desktop_free"));
                if let Err(err) = saved {
                    tracing::warn!("{err}");
                }
            }
            DesktopCommand::KeepPlaces => {
                let size = self.output_size();
                let places: Places = self
                    .desktop
                    .items
                    .iter()
                    .map(|(item, rect)| (item.name.clone(), cell_of(rect.loc, size)))
                    .collect();
                write_places(&places);
                self.desktop.places = Some(places);
                self.desktop.checked = None;
                self.config.desktop_free = true;
                if let Err(err) = config::set("desktop_free = true") {
                    tracing::warn!("{err}");
                }
            }
            DesktopCommand::Wallpaper => config::spawn_asked("NEKOLAND_SETTINGS_PAGE=桌布 nekoland-settings"),
        }
    }
}

/// The applications that open a file of this kind, the default first.
pub(super) fn open_with(path: &Path, paths: &[PathBuf]) -> Vec<Entry> {
    let Some(kind) = gio::File::for_path(path)
        .query_info(
            "standard::content-type",
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        )
        .ok()
        .and_then(|info| info.content_type())
    else {
        return Vec::new();
    };
    gio::AppInfo::recommended_for_type(&kind)
        .into_iter()
        .filter_map(|app| {
            let id = app.id()?.to_string();
            let command = Command::Desktop(DesktopCommand::OpenWith(id, paths.to_vec()));
            Some(Entry::item(app.display_name().to_string(), command))
        })
        .collect()
}

pub fn send_copied(mime_type: &str, paths: &[PathBuf], fd: OwnedFd) {
    let uris: Vec<String> = paths
        .iter()
        .map(|path| gio::File::for_path(path).uri().into())
        .collect();
    let text = match mime_type {
        COPIED_FILES => format!("copy\n{}", uris.join("\n")),
        URI_LIST => uris.iter().flat_map(|uri| [uri.as_str(), "\r\n"]).collect(),
        _ => paths
            .iter()
            .map(|path| path.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\n"),
    };
    std::thread::spawn(move || {
        if let Err(err) = std::fs::File::from(fd).write_all(text.as_bytes()) {
            tracing::warn!("sending copied files: {err}");
        }
    });
}

/// Copies `paths` into `folder` in Nekoland's file operation window, which asks about a
/// name already taken there; a copy into the folder a file is in goes beside it.
pub(super) fn copy_into(paths: &[PathBuf], folder: &Path) {
    let spawned = config::reaped(
        std::process::Command::new("nekoland-fileop")
            .arg("copy")
            .arg(folder)
            .args(paths),
    );
    if let Err(err) = spawned {
        tracing::warn!("nekoland-fileop: {err}");
    }
}

/// The first of `未命名檔案夾`, `未命名檔案夾 2`, … not taken in `folder`.
// A folder holds finitely many names, so the search ends at a free one.
#[allow(clippy::maybe_infinite_iter)]
pub(super) fn new_folder_path(folder: &Path) -> PathBuf {
    (1..)
        .map(|number| match number {
            1 => folder.join(NEW_FOLDER),
            _ => folder.join(format!("{NEW_FOLDER} {number}")),
        })
        .find(|path| !path.exists())
        .expect("some number is free")
}
