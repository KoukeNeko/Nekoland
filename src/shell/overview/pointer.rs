//! The overview under the pointer and the keys: picking a window or a desktop, dragging
//! windows and desktops, the bar's menu, and naming a desktop.

use super::*;

impl Nekoland {
    /// Whether a position is on the desktops' bar, which lies over a panel at the top.
    pub fn overview_covers(&self, pos: Point<f64, Logical>) -> bool {
        self.overview_panel()
            .is_some_and(|panel| pos.y < f64::from(panel.loc.y + panel.size.h))
    }

    /// A click in the overview: on a desktop's name or picture, the add button, a window, or nothing.
    pub fn overview_click(&mut self, pos: Point<f64, Logical>) {
        // A name being typed is taken as it is once anything else is clicked, as on Windows.
        self.finish_renaming(true);
        let Some(overview) = &self.overview else {
            return;
        };
        // The close button of a desktop, over the corner of its picture, comes first.
        if let (Some(index), Some((rect, _))) = (overview.hovered_desktop, self.overview_close_button()) {
            if rect.to_f64().contains(pos) {
                // The others close up over where it was.
                if let Some(overview) = self.overview.as_mut().filter(|overview| index < overview.glides.len()) {
                    overview.glides.remove(index);
                }
                self.remove_workspace(index);
                return;
            }
        }
        let items = if overview.expansion >= 0.5 {
            &overview.bar.expanded_items
        } else {
            &overview.bar.strip_items
        };
        // Off the bar, or with no bar, the applications take what they are shown over.
        let bar = overview
            .apps
            .as_ref()
            .is_none_or(|apps| apps.style() == crate::config::AppsView::Overview);
        if overview.apps.is_some() && !(bar && items.iter().any(|item| item.rect.to_f64().contains(pos))) {
            self.apps_press(pos);
            return;
        }
        let action = items
            .iter()
            .find(|item| item.rect.to_f64().contains(pos))
            .map(|item| item.action);
        let opened_up = overview.expansion >= 0.5;
        match action {
            // On the opened-up bar the press may become a drag of the desktop along it; let
            // go unmoved, it is picked then.
            Some(BarAction::Switch(index)) if opened_up => {
                let left = self
                    .overview_thumbnails()
                    .get(index)
                    .map_or(pos.x, |(_, rect)| f64::from(rect.loc.x));
                if let Some(overview) = &mut self.overview {
                    overview.desktop_drag = Some(DesktopDrag {
                        index,
                        start: pos,
                        grab: pos.x - left,
                        x: pos.x,
                        moving: false,
                    });
                }
            }
            Some(BarAction::Switch(index)) => self.pick_desktop(index),
            Some(BarAction::Rename(index)) => self.start_renaming(index),
            Some(BarAction::Add) => {
                self.add_workspace();
                self.rebuild_overview();
            }
            // On a window, the press may become a drag; it is picked when let go unmoved.
            None => match overview
                .slots
                .iter()
                .rposition(|slot| slot.now.to_f64().contains(pos))
            {
                Some(index) => {
                    let rect = overview.slots[index].now.to_f64();
                    let grab = (
                        (pos.x - rect.loc.x) / rect.size.w.max(1.0),
                        (pos.y - rect.loc.y) / rect.size.h.max(1.0),
                    );
                    if let Some(overview) = &mut self.overview {
                        overview.drag = Some(Drag {
                            slot: index,
                            start: pos,
                            grab,
                            moving: false,
                        });
                    }
                }
                None => self.close_overview(None),
            },
        }
    }

    /// As on the Mac, picking a desktop goes to it and leaves the overview, whose closing is
    /// the way there: the desktops do not slide past each other as well.
    pub(super) fn pick_desktop(&mut self, index: usize) {
        self.show_workspace(index, false);
        self.close_overview(None);
    }

    /// The pointer moved with a window or a desktop held: far enough, and it is being
    /// dragged. A desktop dragged takes the place of the one it is over, which moves aside.
    pub fn overview_motion(&mut self, pos: Point<f64, Logical>) {
        self.apps_motion(pos);
        let Some(overview) = self.overview.as_mut() else {
            return;
        };
        if let Some(drag) = overview.desktop_drag.as_mut() {
            drag.x = pos.x;
            if !drag.moving && (pos.x - drag.start.x).hypot(pos.y - drag.start.y) > DRAG_THRESHOLD {
                drag.moving = true;
            }
            let from = drag.index;
            let over = (overview.bar.thumbnails.iter()).position(|place| {
                let reach = f64::from(THUMBNAIL_GAP) / 2.0;
                pos.x >= f64::from(place.loc.x) - reach && pos.x < f64::from(place.loc.x + place.size.w) + reach
            });
            if let Some(to) = over.filter(|&to| drag.moving && to != from) {
                drag.index = to;
                let glide = overview.glides.remove(from);
                overview.glides.insert(to, glide);
                self.move_workspace(from, to);
                self.refresh_overview_bar();
            }
        }
        if let Some(drag) = self.overview.as_mut().and_then(|overview| overview.drag.as_mut()) {
            let (dx, dy) = (pos.x - drag.start.x, pos.y - drag.start.y);
            if !drag.moving && dx.hypot(dy) > DRAG_THRESHOLD {
                drag.moving = true;
            }
        }
    }

    /// A button came up in the overview: a window let go unmoved is picked; one dragged
    /// onto a desktop goes there, onto the add button to a new desktop.
    pub fn overview_release(&mut self, pos: Point<f64, Logical>) {
        if let Some(drag) = self.overview.as_mut().and_then(|overview| overview.desktop_drag.take()) {
            if !drag.moving {
                self.pick_desktop(drag.index);
            }
            return;
        }
        if self.apps_shown() {
            self.apps_release(pos);
            return;
        }
        let Some(overview) = self.overview.as_mut() else {
            return;
        };
        let Some(drag) = overview.drag.take() else {
            return;
        };
        let Some(window) = overview.slots.get(drag.slot).map(|slot| slot.window.clone()) else {
            return;
        };
        if !drag.moving {
            self.close_overview(Some(window));
            return;
        }
        let target = overview
            .bar
            .expanded_items
            .iter()
            .find(|item| item.rect.to_f64().contains(pos))
            .map(|item| item.action);
        match target {
            Some(BarAction::Switch(index) | BarAction::Rename(index)) => self.move_to_workspace(&window, index),
            Some(BarAction::Add) => {
                let index = self.workspaces.count();
                self.add_workspace();
                self.move_to_workspace(&window, index);
            }
            // Let go anywhere else, it goes back to its place.
            None => return,
        }
        self.rebuild_overview();
    }
}

impl Nekoland {
    /// The wallpaper of a desktop, when it is not the one drawn now, which shows only the
    /// desktop shown.
    pub fn overview_own_wallpaper(&self, index: usize) -> Option<String> {
        let shown = self.desktop_wallpaper(self.workspaces.active);
        self.desktop_wallpaper(index).filter(|wallpaper| Some(wallpaper) != shown.as_ref())
    }

    /// Draws the desktops' bar again as it is now, where the desktops have not come or gone.
    pub(super) fn refresh_overview_bar(&mut self) {
        let Some(output) = self.output_area() else {
            return;
        };
        let bar = self.spaces_bar(output);
        if let Some(overview) = &mut self.overview {
            overview.bar = bar;
        }
    }

    /// The wheel over the opened-up bar scrolls along its pictures, when they do not all fit.
    /// Returns whether it did.
    pub fn overview_scroll(&mut self, pos: Point<f64, Logical>, amount: f64) -> bool {
        let Some(overview) = self.overview.as_mut() else {
            return false;
        };
        let on_bar = overview.expansion >= 0.5
            && pos.y < f64::from(overview.bar.area.loc.y + expanded_height(overview.bar.area));
        if !on_bar || overview.bar.scroll_end <= 0.0 || amount == 0.0 {
            return false;
        }
        let scroll = (overview.bar.scroll + amount * 3.0).clamp(0.0, overview.bar.scroll_end);
        // Scrolling moves only the pictures and where they are clicked, as `bar_row` places
        // them: nothing drawn changes, so nothing is drawn again.
        let by = Point::from(((overview.bar.scroll.round() - scroll.round()) as i32, 0));
        overview.bar_scroll = Some(scroll);
        overview.bar.scroll = scroll;
        for rect in &mut overview.bar.thumbnails {
            rect.loc += by;
        }
        for item in &mut overview.bar.expanded_items {
            if !matches!(item.action, BarAction::Add) {
                item.rect.loc += by;
            }
        }
        true
    }

    /// A right click on a desktop's name or picture opens what can be done to it, as
    /// Windows' Task View does. Returns whether it was on one.
    pub fn overview_desktop_menu(&mut self, pos: Point<f64, Logical>) -> bool {
        let Some(overview) = &self.overview else {
            return false;
        };
        if overview.apps.as_ref().is_some_and(|apps| apps.style() != crate::config::AppsView::Overview) {
            return false;
        }
        let items = if overview.expansion >= 0.5 {
            &overview.bar.expanded_items
        } else {
            &overview.bar.strip_items
        };
        let Some(index) = items
            .iter()
            .find(|item| item.rect.to_f64().contains(pos))
            .and_then(|item| match item.action {
                BarAction::Switch(index) | BarAction::Rename(index) => Some(index),
                BarAction::Add => None,
            })
        else {
            return false;
        };
        self.finish_renaming(true);
        let count = self.workspaces.count();
        let own = self.workspaces.wallpaper(index).map(str::to_string);
        let mut choices = wallpaper_choices();
        if let Some(own) = own.as_ref().filter(|own| !choices.contains(own)) {
            choices.insert(0, own.clone());
        }
        let mut wallpapers = vec![
            Entry::item("與其他桌面相同", Command::Workspace(WorkspaceCommand::Wallpaper(index, None)))
                .checked(own.is_none()),
            Entry::separator(),
        ];
        wallpapers.extend(choices.into_iter().map(|path| {
            let name = std::path::Path::new(&path)
                .file_stem()
                .map_or_else(|| path.clone(), |stem| stem.to_string_lossy().into_owned());
            let checked = own.as_ref() == Some(&path);
            Entry::item(name, Command::Workspace(WorkspaceCommand::Wallpaper(index, Some(path)))).checked(checked)
        }));
        let entries = vec![
            Entry::item("重新命名", Command::Workspace(WorkspaceCommand::Rename(index))),
            Entry::submenu("桌布", wallpapers),
            Entry::separator(),
            Entry::item("向左移", Command::Workspace(WorkspaceCommand::Move(index, index.wrapping_sub(1))))
                .enabled(index > 0),
            Entry::item("向右移", Command::Workspace(WorkspaceCommand::Move(index, index + 1)))
                .enabled(index + 1 < count),
            Entry::separator(),
            Entry::item("關閉", Command::Workspace(WorkspaceCommand::Close(index))).enabled(count > 1),
        ];
        self.open_menu_at(entries, pos.to_i32_round());
        true
    }

    /// What the desktops' menu in the overview asked for.
    pub fn workspace_command(&mut self, command: WorkspaceCommand) {
        match command {
            WorkspaceCommand::Rename(index) => self.start_renaming(index),
            WorkspaceCommand::Move(from, to) => {
                if let Some(overview) = self.overview.as_mut().filter(|overview| from < overview.glides.len() && to < overview.glides.len()) {
                    let glide = overview.glides.remove(from);
                    overview.glides.insert(to, glide);
                }
                self.move_workspace(from, to);
                self.refresh_overview_bar();
            }
            WorkspaceCommand::Wallpaper(index, path) => {
                self.set_workspace_wallpaper(index, path);
                self.refresh_overview_bar();
            }
            WorkspaceCommand::Close(index) => {
                if let Some(overview) = self.overview.as_mut().filter(|overview| index < overview.glides.len()) {
                    overview.glides.remove(index);
                }
                self.remove_workspace(index);
            }
        }
    }

    /// Starts typing a desktop's name where it is shown, the bar held open meanwhile.
    pub(super) fn start_renaming(&mut self, index: usize) {
        let name = self.workspaces.name(index);
        let Some(overview) = self.overview.as_mut() else {
            return;
        };
        overview.renaming = Some(Naming {
            index,
            text: name,
            chosen: true,
            preedit: String::new(),
            ime_focused: false,
            candidates: None,
            candidates_id: Id::new(),
        });
        overview.expanding = true;
        self.refresh_overview_bar();
    }

    /// Stops typing a desktop's name, taking what was typed or not.
    pub(super) fn finish_renaming(&mut self, take: bool) {
        let Some(naming) = self.overview.as_mut().and_then(|overview| overview.renaming.take()) else {
            return;
        };
        if take {
            self.rename_workspace(naming.index, &naming.text);
        }
        self.refresh_overview_bar();
    }

    /// A key while a desktop's name is being typed: Return takes it, Escape leaves it as it
    /// was. Returns whether one was being typed.
    pub fn overview_rename_key(&mut self, sym: Keysym, typed: Option<char>) -> bool {
        let Some(naming) = self.overview.as_mut().and_then(|overview| overview.renaming.as_mut()) else {
            return false;
        };
        match sym {
            Keysym::Return | Keysym::KP_Enter | Keysym::Escape => {
                self.finish_renaming(sym != Keysym::Escape);
                return true;
            }
            Keysym::BackSpace => {
                if std::mem::take(&mut naming.chosen) {
                    naming.text.clear();
                } else {
                    naming.text.pop();
                }
            }
            // The arrows let the name go, to be added to rather than replaced.
            Keysym::Left | Keysym::Right | Keysym::Home | Keysym::End => naming.chosen = false,
            _ => match typed.filter(|character| !character.is_control()) {
                Some(character) => naming.insert(&character.to_string()),
                None => return true,
            },
        }
        self.refresh_overview_bar();
        true
    }

    /// What the input method says goes into a desktop's name being typed. Returns whether
    /// one was being typed.
    pub fn overview_rename_ime(&mut self, event: crate::ime::ImeEvent) -> bool {
        use crate::ime::ImeEvent;
        let Some(naming) = self.overview.as_mut().and_then(|overview| overview.renaming.as_mut()) else {
            return false;
        };
        match event {
            ImeEvent::Commit(text) => naming.insert(&text),
            ImeEvent::Preedit(text) => naming.preedit = text,
            ImeEvent::Candidates(candidates) => {
                naming.candidates = candidates.and_then(|candidates| {
                    let picture = crate::appgrid::draw_candidates(&candidates)?;
                    Some((candidates, picture))
                });
                return true;
            }
            ImeEvent::Key(raw) => {
                let sym = Keysym::from(raw);
                return self.overview_rename_key(sym, sym.key_char());
            }
            ImeEvent::Gone => return false,
        }
        self.refresh_overview_bar();
        true
    }
}
